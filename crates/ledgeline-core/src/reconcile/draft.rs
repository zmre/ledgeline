//! What is ticked so far, kept so a statement can be left half done.
//!
//! One hidden file per device beside the journal. In it an account and
//! commodity has at most one `[[draft]]` for its next statement and one for
//! each finished one being done again, so doing March over leaves a half-done
//! April alone. Its date isn't what tells it apart: it can still be changed.
//! The journal itself says nothing until the statement is finished, and then
//! the draft goes.
//!
//! A tick is kept under [`Row::id`], which survives the entry moving, being
//! categorised or being cleared. The date, amount and payee are kept beside it
//! for the ones that don't survive: an entry whose amount was corrected is no
//! longer the one that was ticked, and a person is told which
//! ([`Draft::resume`]) instead of the count going down by itself.
//!
//! The file is a convenience and it travels with the books, so its text is read
//! leniently: what makes no sense is left out, and a file that makes none at
//! all is no drafts. A file that can't be opened is another matter, and the
//! caller's: there may be ticks in it.

use super::session::{Group, Session, alike};
use crate::decimal::Dec;
use crate::feeds::devices::DeviceId;
use crate::model::Commodity;
use std::collections::HashSet;
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, TableLike, value};

/// The most of a draft file that is read.
pub const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;

const VERSION: i64 = 1;

const HEADER: &str = "# Statements being reconciled on one computer. Ledgeline removes each when it \
                      is finished.\n# Safe to delete: only the ticks are lost.\n";

/// The name of the file `device` keeps its drafts in.
#[must_use]
pub fn file_name(device: &DeviceId) -> String {
    format!(".ledgeline-reconcile-{device}.toml")
}

/// A ticked entry, as it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tick {
    /// Its [`Row::id`](super::Row::id).
    pub id: String,
    pub date: String,
    pub quantity: Dec,
    pub description: String,
}

/// One statement, half done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub account: String,
    pub commodity: Commodity,
    /// The statement's date.
    pub date: String,
    /// The balance typed so far, in the journal's sign.
    pub statement: Option<Dec>,
    pub inclusive: Option<bool>,
    /// The date of the statement this one replaces.
    pub reopen: Option<String>,
    pub ticked: Vec<Tick>,
    /// Ticked once, and known to be gone. They are only named, so that a
    /// person isn't told of one twice or not at all.
    pub lost: Vec<Tick>,
}

impl Draft {
    fn is(&self, account: &str, commodity: &Commodity, reopen: Option<&str>) -> bool {
        self.account == account && self.commodity == *commodity && self.reopen.as_deref() == reopen
    }

    /// What is still ticked in `session`, and what was ticked and is no longer
    /// there to tick, or is now dated after the statement.
    ///
    /// Entries that say the same are numbered in order, so when one of them
    /// goes the last number does: its tick is then another's of them. One that
    /// was lost before takes no other's place, which may have been unticked
    /// since, and isn't lost once its entry is back.
    #[must_use]
    pub fn resume(&self, session: &Session) -> (HashSet<String>, Vec<&Tick>) {
        let there: Vec<&str> = session
            .rows
            .iter()
            .filter(|row| row.group != Group::After)
            .map(|row| row.id.as_str())
            .collect();
        let ids: HashSet<&str> = there.iter().copied().collect();
        let (same, gone): (Vec<&Tick>, Vec<&Tick>) = self
            .ticked
            .iter()
            .partition(|tick| ids.contains(tick.id.as_str()));
        let mut kept: HashSet<String> = same.into_iter().map(|tick| tick.id.clone()).collect();
        let mut lost: Vec<&Tick> = gone
            .into_iter()
            .filter(|tick| {
                let twin = there
                    .iter()
                    .find(|id| alike(id) == alike(&tick.id) && !kept.contains(**id));
                twin.is_none_or(|id| !kept.insert((*id).to_string()))
            })
            .collect();
        for tick in &self.lost {
            if !ids.contains(tick.id.as_str()) && lost.iter().all(|other| other.id != tick.id) {
                lost.push(tick);
            }
        }
        (kept, lost)
    }
}

/// Every draft in one file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Drafts(Vec<Draft>);

impl Drafts {
    /// The drafts in `text`, without the parts that can't be read.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        if text.len() > MAX_FILE_BYTES {
            return Self::default();
        }
        let Ok(document) = text.parse::<DocumentMut>() else {
            return Self::default();
        };
        if document.get("version").and_then(Item::as_integer) != Some(VERSION) {
            return Self::default();
        }
        let mut drafts = Self::default();
        for table in document
            .get("draft")
            .and_then(Item::as_array_of_tables)
            .into_iter()
            .flatten()
        {
            if let Some(draft) = read(table) {
                drafts.put(draft);
            }
        }
        drafts
    }

    /// The file's text, or `None` when there is nothing to keep.
    #[must_use]
    pub fn to_text(&self) -> Option<String> {
        if self.0.is_empty() {
            return None;
        }
        let mut document = DocumentMut::new();
        document["version"] = value(VERSION);
        let tables: ArrayOfTables = self.0.iter().map(write).collect();
        document["draft"] = Item::ArrayOfTables(tables);
        Some(format!("{HEADER}{document}"))
    }

    pub fn iter(&self) -> impl Iterator<Item = &Draft> {
        self.0.iter()
    }

    /// The account's next statement (`reopen` is `None`), or the one that is to
    /// replace the statement of the day `reopen`.
    #[must_use]
    pub fn get(
        &self,
        account: &str,
        commodity: &Commodity,
        reopen: Option<&str>,
    ) -> Option<&Draft> {
        self.0
            .iter()
            .find(|draft| draft.is(account, commodity, reopen))
    }

    /// The one to go on with when nobody says which: the next statement, else
    /// one being done again.
    #[must_use]
    pub fn first(&self, account: &str, commodity: &Commodity) -> Option<&Draft> {
        self.get(account, commodity, None).or_else(|| {
            self.0
                .iter()
                .find(|draft| draft.account == account && draft.commodity == *commodity)
        })
    }

    /// Keep `draft`, in place of the earlier one of the same statement.
    pub fn put(&mut self, draft: Draft) {
        self.remove(&draft.account, &draft.commodity, draft.reopen.as_deref());
        self.0.push(draft);
    }

    /// Whether there was one to remove.
    pub fn remove(&mut self, account: &str, commodity: &Commodity, reopen: Option<&str>) -> bool {
        self.keep(|draft| !draft.is(account, commodity, reopen))
    }

    /// The statement is finished. A new one makes every draft of an earlier one
    /// done again pointless too: only the newest can be.
    pub fn finished(&mut self, account: &str, commodity: &Commodity, reopen: Option<&str>) -> bool {
        match reopen {
            Some(_) => self.remove(account, commodity, reopen),
            None => self.keep(|draft| draft.account != account || draft.commodity != *commodity),
        }
    }

    /// Whether any were left out.
    fn keep(&mut self, wanted: impl Fn(&Draft) -> bool) -> bool {
        let before = self.0.len();
        self.0.retain(wanted);
        self.0.len() != before
    }
}

fn read(table: &dyn TableLike) -> Option<Draft> {
    let text = |key: &str| table.get(key).and_then(Item::as_str).map(str::to_string);
    let ticks = |key: &str| {
        table
            .get(key)
            .and_then(Item::as_array)
            .into_iter()
            .flatten()
            .filter_map(|tick| {
                let mut fields = tick.as_array()?.iter().map(|field| field.as_str());
                let mut next = || Some(fields.next()??.to_string());
                Some(Tick {
                    id: next()?,
                    date: next()?,
                    quantity: Dec::parse(&next()?, '.').ok()?,
                    description: next()?,
                })
            })
            .collect()
    };
    Some(Draft {
        account: text("account")?,
        commodity: Commodity(text("commodity")?),
        date: text("date")?,
        statement: text("statement").and_then(|typed| Dec::parse(&typed, '.').ok()),
        inclusive: table.get("inclusive").and_then(Item::as_bool),
        reopen: text("reopen"),
        ticked: ticks("ticked"),
        lost: ticks("lost"),
    })
}

fn write(draft: &Draft) -> Table {
    let mut table = Table::new();
    table["account"] = value(&draft.account);
    table["commodity"] = value(&draft.commodity.0);
    table["date"] = value(&draft.date);
    if let Some(statement) = draft.statement {
        table["statement"] = value(statement.plain());
    }
    if let Some(inclusive) = draft.inclusive {
        table["inclusive"] = value(inclusive);
    }
    if let Some(reopen) = &draft.reopen {
        table["reopen"] = value(reopen);
    }
    table["ticked"] = value(rows(&draft.ticked));
    if !draft.lost.is_empty() {
        table["lost"] = value(rows(&draft.lost));
    }
    table
}

fn rows(ticks: &[Tick]) -> Array {
    let mut rows = Array::new();
    for tick in ticks {
        let mut one: toml_edit::Value = [
            tick.id.as_str(),
            &tick.date,
            &tick.quantity.plain(),
            &tick.description,
        ]
        .into_iter()
        .collect::<Array>()
        .into();
        // One to a line, so two versions of the file can be compared.
        one.decor_mut().set_prefix("\n  ");
        rows.push_formatted(one);
    }
    if !rows.is_empty() {
        rows.set_trailing("\n");
        rows.set_trailing_comma(true);
    }
    rows
}
