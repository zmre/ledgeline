//! Entry templates (plan 59 F4–F7): an ordinary transaction tagged
//! `template:NAME` is both real data and the shape of the next entry like
//! it. No separate file, no config.
//!
//! ```journal
//! 2026-12-08 Lift  ; session:A, template:Lift
//!     (fitness:lift:squat:reps)        15 rep
//!     (fitness:lift:squat:volume)    3375 lb
//!     (fitness:lift:squat:weight)    = 225 lb
//! ```
//!
//! - **Finding them** ([`Templates::read`]): every journal-file transaction
//!   whose own tags hold `template:`. Two of one name: the latest by date
//!   wins (then the later in file order), and a warning says so.
//! - **Untrusted** (F10): names and values come from journals. A name is
//!   trimmed, at most [`MAX_NAME_CHARS`] characters, with no control
//!   character; a template's text is bounded like a full entry's; the list
//!   holds at most [`MAX_TEMPLATES`]. Anything else is left out with a
//!   warning. Callers show all of it as text.
//! - **Using one** gives its description, its tags but `template:`, and its
//!   rows' accounts, commodities, level and real flags; its amounts are
//!   only hints. The new entry doesn't carry `template:`.
//! - **Last used** ([`Template::last_used`]): the latest other transaction
//!   with the template's description and accounts, so recent slots know a
//!   template was used without any marker in the books.
//! - **Making one** from an existing entry ([`mark_template`]) adds the tag to
//!   its header comment and nothing else (core's `set_txn_tag`),
//!   revision-checked.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use ledgeline_core::Dec;
use ledgeline_core::edit::JournalEditor;
use ledgeline_core::model::{Journal, PostingType, Transaction};
use ledgeline_core::vault::{Vault, VaultPath};

use super::TrackError;
use super::entry::{Format, Outside};
use super::full::{MAX_COMMODITY_CHARS, MAX_ROWS, MAX_TEXT_CHARS};
use crate::Warning;

/// The tag that makes a transaction a template.
pub const TEMPLATE_TAG: &str = "template";

/// The longest template name, in characters.
pub const MAX_NAME_CHARS: usize = 64;

/// The most templates read.
pub const MAX_TEMPLATES: usize = 200;

/// One row of a template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateRow {
    /// The account.
    pub account: String,
    /// The template's own amount (a hint; a level's reading); `None` for a
    /// real row left to balance.
    pub amount: Option<Dec>,
    /// The commodity, if any.
    pub commodity: Option<String>,
    /// A balance assignment.
    pub level: bool,
    /// A real posting.
    pub real: bool,
}

/// One template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    /// Its name (the `template:` value, trimmed).
    pub name: String,
    /// The transaction's date.
    pub date: String,
    /// The transaction's description.
    pub description: String,
    /// Its tags but `template:` and hidden ones (`_…`).
    pub tags: Vec<(String, String)>,
    /// Its rows.
    pub rows: Vec<TemplateRow>,
    /// The file it is in (as the parser resolved it).
    pub file: PathBuf,
    /// Its header's line in that file.
    pub line: u32,
    /// The latest date of another transaction with its description and
    /// accounts.
    pub last_used: Option<String>,
}

/// Every template in a journal, by name, and what couldn't be read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Templates {
    /// The templates, sorted by name.
    pub list: Vec<Template>,
    /// Ties and templates left out, in words.
    pub warnings: Vec<Warning>,
}

/// `name` as a template name: trimmed, non-empty, short, a tag value
/// hledger reads back as itself.
///
/// # Errors
/// [`TrackError::Invalid`] saying why.
pub fn check_name(name: &str) -> Result<String, TrackError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(TrackError::Invalid("give the template a name".to_string()));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(TrackError::Invalid(format!(
            "a template's name is at most {MAX_NAME_CHARS} characters"
        )));
    }
    if name.contains([',', ';', '\n', '\r']) || name.chars().any(char::is_control) {
        return Err(TrackError::Invalid(
            "a template's name can't hold `,`, `;` or a line break".to_string(),
        ));
    }
    Ok(name.to_string())
}

/// Refuse `name` when a template has it already.
///
/// # Errors
/// [`TrackError::Invalid`] naming where it is.
pub fn check_free(templates: &Templates, name: &str) -> Result<(), TrackError> {
    match templates.get(name) {
        Some(taken) => Err(TrackError::Invalid(format!(
            "a template is already called `{name}` ({}:{}); pick another name",
            file_name(&taken.file),
            taken.line
        ))),
        None => Ok(()),
    }
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A text from the books short and clean enough to show and prefill.
fn clean(text: &str, max: usize) -> bool {
    text.chars().count() <= max && !text.chars().any(char::is_control)
}

impl Templates {
    /// The templates in `journal`'s journal files.
    #[must_use]
    pub fn read(journal: &Journal) -> Self {
        let mut warnings = Vec::new();
        let mut found: Vec<Template> = Vec::new();
        for txn in &journal.transactions {
            let Some((_, raw)) = txn.tags.iter().find(|(n, _)| n == TEMPLATE_TAG) else {
                continue;
            };
            let at = format!("{}:{}", file_name(&txn.source_file), txn.source_span.0.line);
            let name = match check_name(raw) {
                Ok(name) => name,
                Err(why) => {
                    warnings.push(Warning::new(
                        None,
                        format!("{at}: the template name is left out: {why}"),
                    ));
                    continue;
                }
            };
            match template_of(txn, name.clone()) {
                Ok(template) => {
                    if let Some(old) = found.iter_mut().find(|t| t.name == template.name) {
                        // The latest by date wins; on one date, the later in file order.
                        let (kept, dropped) = if template.date >= old.date {
                            (template, old.clone())
                        } else {
                            (old.clone(), template)
                        };
                        warnings.push(Warning::new(
                            None,
                            format!(
                                "two transactions are template `{}` ({}:{} and {}:{}); the \
                                 latest, dated {}, is used",
                                kept.name,
                                file_name(&dropped.file),
                                dropped.line,
                                file_name(&kept.file),
                                kept.line,
                                kept.date
                            ),
                        ));
                        *old = kept;
                    } else if found.len() < MAX_TEMPLATES {
                        found.push(template);
                    } else {
                        warnings.push(Warning::new(
                            None,
                            format!(
                                "{at}: more than {MAX_TEMPLATES} templates; the rest are left out"
                            ),
                        ));
                        break;
                    }
                }
                Err(why) => warnings.push(Warning::new(
                    None,
                    format!("{at}: template `{name}` is left out: {why}"),
                )),
            }
        }
        for template in &mut found {
            template.last_used = last_used(journal, template);
        }
        found.sort_by(|a, b| a.name.cmp(&b.name));
        Self {
            list: found,
            warnings,
        }
    }

    /// The template called exactly `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Template> {
        self.list.iter().find(|t| t.name == name.trim())
    }
}

/// `txn` as the template `name`, or why it can't be one.
fn template_of(txn: &Transaction, name: String) -> Result<Template, &'static str> {
    if !clean(&txn.description, MAX_TEXT_CHARS) {
        return Err("its description is too long");
    }
    let written: Vec<_> = txn
        .postings
        .iter()
        .filter(|p| p.generated.is_none())
        .collect();
    if written.is_empty() || written.len() > MAX_ROWS {
        return Err("full entry writes 1 to 40 rows");
    }
    let mut rows = Vec::with_capacity(written.len());
    for posting in written {
        if posting.ptype == PostingType::BalancedVirtual {
            return Err("it has a [balanced virtual] posting, which full entry doesn't write");
        }
        if posting.amounts.len() > 1 || posting.amounts.iter().any(|a| a.cost.is_some()) {
            return Err("it has a posting with several amounts or a cost");
        }
        if !clean(posting.account.as_str(), MAX_TEXT_CHARS) {
            return Err("an account name is too long");
        }
        let level = posting.is_balance_assignment();
        let amount = if level {
            posting.balance_assertion.as_ref().map(|b| &b.amount)
        } else if posting.elided {
            None
        } else {
            posting.amounts.first()
        };
        let commodity = amount
            .map(|a| a.commodity.to_string())
            .filter(|c| !c.is_empty());
        if commodity
            .as_deref()
            .is_some_and(|c| !clean(c, MAX_COMMODITY_CHARS))
        {
            return Err("a commodity is too long");
        }
        rows.push(TemplateRow {
            account: posting.account.to_string(),
            amount: amount.map(|a| a.quantity),
            commodity,
            level,
            real: posting.ptype == PostingType::Regular,
        });
    }
    let tags = txn
        .tags
        .iter()
        .filter(|(n, _)| n != TEMPLATE_TAG && !n.starts_with('_'))
        .filter(|(n, v)| clean(n, MAX_NAME_CHARS) && clean(v, MAX_TEXT_CHARS))
        .map(|(n, v)| (n.clone(), v.trim().to_string()))
        .collect();
    Ok(Template {
        name,
        date: txn.date.clone(),
        description: txn.description.clone(),
        tags,
        rows,
        file: txn.source_file.clone(),
        line: txn.source_span.0.line,
        last_used: None,
    })
}

/// The latest date of a transaction other than `template` itself with its
/// description and set of accounts.
fn last_used(journal: &Journal, template: &Template) -> Option<String> {
    let accounts: BTreeSet<&str> = template.rows.iter().map(|r| r.account.as_str()).collect();
    journal
        .transactions
        .iter()
        .filter(|t| !(t.source_file == template.file && t.source_span.0.line == template.line))
        .filter(|t| t.description == template.description)
        .filter(|t| {
            t.postings
                .iter()
                .filter(|p| p.generated.is_none())
                .map(|p| p.account.as_str())
                .collect::<BTreeSet<_>>()
                == accounts
        })
        .map(|t| t.date.clone())
        .max()
}

/// Where an existing entry is: as the tracker detail's recent entries list
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryAt {
    /// Its file.
    pub file: VaultPath,
    /// Its header's line.
    pub line: u32,
    /// Its date, checked against what is at that line now.
    pub date: String,
    /// Its description (the detail's note), checked too when given: a
    /// different entry moved to the same line on the same date is not it.
    pub description: Option<String>,
}

/// What [`mark_template`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marked {
    /// The file edited.
    pub file: VaultPath,
    /// The template's name.
    pub name: String,
}

/// Make the entry at `at` the template `name` (F5): `template:NAME` joins its
/// header comment, and nothing else in the file moves. Revision-checked.
///
/// # Errors
/// [`TrackError::Invalid`] for a bad or taken name, or an entry in a time
/// file; [`TrackError::Changed`] when the entry at `at` isn't the one listed
/// any more (or the file changed on disk); [`TrackError::Outside`] for a file
/// outside the folder with [`Outside::Refuse`]; [`TrackError::Edit`] or
/// [`TrackError::Write`] otherwise. Nothing is written on any error.
pub fn mark_template(
    vault: Arc<dyn Vault>,
    main: &VaultPath,
    at: &EntryAt,
    name: &str,
    outside: Outside,
) -> Result<Marked, TrackError> {
    let name = check_name(name)?;
    if Format::of(&at.file) != Format::Journal {
        return Err(TrackError::Invalid(
            "only a journal entry can be a template; that one is in a time file".to_string(),
        ));
    }
    let mut editor = JournalEditor::open_in(vault, main.clone())?;
    if outside == Outside::Refuse && editor.is_outside_folder(&at.file) {
        return Err(TrackError::Outside(at.file.to_string()));
    }
    let templates = Templates::read(editor.journal());
    let index = editor
        .journal()
        .transactions
        .iter()
        .find(|t| {
            t.source_span.0.line == at.line
                && editor.source_path(&t.source_file).as_ref() == Some(&at.file)
        })
        .filter(|t| t.date == at.date)
        .filter(|t| {
            at.description
                .as_deref()
                .is_none_or(|d| d.trim() == t.description.trim())
        })
        .map(|t| {
            (
                t.index,
                t.tags
                    .iter()
                    .any(|(n, v)| n == TEMPLATE_TAG && v.trim() == name),
            )
        })
        .ok_or(TrackError::Changed)?;
    let (index, already) = index;
    if !already {
        check_free(&templates, &name)?;
        editor.set_txn_tag(index, TEMPLATE_TAG, Some(&name))?;
        editor.save()?;
    }
    Ok(Marked {
        file: at.file.clone(),
        name,
    })
}
