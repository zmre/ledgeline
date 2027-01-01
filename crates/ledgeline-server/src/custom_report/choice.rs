//! Which block of which report the Custom tab shows, per set of books, in the
//! global `ui-prefs.toml`:
//!
//! ```toml
//! [ledgers."/Users/me/books/main.journal"]
//! customReport = { file = "reports/spending.md", block = "lr-top-payees", index = 2, others = ["lr-1f0c22ab"], title = "Top payees", ownTitle = "Top payees" }
//! ```
//!
//! Not one of the settings the page can save (`PATCH /api/ui-prefs` doesn't
//! know the key): it names a file to read, and only this server decides those.
//! Titles are the user's words, so protected books keep the choice in a file of
//! that name inside them ([`ui_prefs::books_text`]).
//!
//! The session keeps it instead when the file can't hold it: the browser
//! harness, a settings file managed elsewhere (a symlink), no config folder.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use ledgeline_core::ui_prefs::ledger_tables;
use reporter_core::Report;
use reporter_core::report::Block;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, TableLike, Value};

use crate::AppState;
use crate::error::AppError;
use crate::ui_prefs;

const LEDGERS: &str = "ledgers";
const KEY: &str = "customReport";
/// Written only when it has one.
const OWN_TITLE: &str = "ownTitle";
/// Written only when it isn't the id.
const TEXT: &str = "text";
/// Written only when it is on.
const INCLUDE_CHART: &str = "includeChart";

/// The block to show, by everything that could still find it later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Choice {
    /// The report: relative to the books' folder, or absolute when the user
    /// browsed to one elsewhere.
    pub file: String,
    /// The block's id: the one written in it, or one made from its text.
    pub block: String,
    /// The id made from its text, which tells it from another block with the
    /// same id written in it.
    pub text: String,
    /// Its place in the report, from 0.
    pub index: usize,
    /// The ids of the report's other blocks, by the same rule: what it is not.
    pub others: Vec<String>,
    pub title: String,
    /// The title written in the block and in no other, which still says which
    /// one it is after both the block and others changed.
    pub own_title: Option<String>,
    /// Whether the export to Excel includes the chart. Kept when another
    /// block is chosen.
    pub include_chart: bool,
}

impl Choice {
    /// Block `index` of the `report` at `file`, whose blocks have these
    /// `titles`; `None` when it has no such block.
    pub fn of(
        file: String,
        report: &Report,
        titles: &[String],
        index: usize,
        include_chart: bool,
    ) -> Option<Self> {
        let block = report.blocks.get(index)?;
        let written = own_title(block);
        let same = report.blocks.iter().filter(|b| own_title(b) == written);
        let only_one = same.count() == 1;
        Some(Self {
            file,
            block: block.own_id(),
            text: block.text_id(),
            index,
            others: report
                .blocks
                .iter()
                .filter(|other| other.id != block.id)
                .map(Block::own_id)
                .collect(),
            title: titles.get(index).cloned().unwrap_or_default(),
            own_title: written.filter(|_| only_one),
            include_chart,
        })
    }

    fn from_toml(table: &dyn TableLike) -> Option<Self> {
        let text = |key: &str| Some(table.get(key)?.as_str()?.to_string());
        let number = |key: &str| usize::try_from(table.get(key)?.as_integer()?).ok();
        let flag = |key: &str| table.get(key).and_then(Item::as_bool).unwrap_or(false);
        let block = text("block")?;
        Some(Self {
            file: text("file")?,
            text: text(TEXT).unwrap_or_else(|| block.clone()),
            block,
            index: number("index").unwrap_or(0),
            others: table
                .get("others")
                .and_then(Item::as_array)
                .into_iter()
                .flatten()
                .filter_map(|id| Some(id.as_str()?.to_string()))
                .collect(),
            title: text("title").unwrap_or_default(),
            own_title: text(OWN_TITLE),
            include_chart: flag(INCLUDE_CHART),
        })
    }

    fn to_toml(&self) -> InlineTable {
        let number = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
        let mut table = InlineTable::from_iter([
            ("file", Value::from(self.file.as_str())),
            ("block", self.block.as_str().into()),
            ("index", number(self.index).into()),
            ("others", Array::from_iter(&self.others).into()),
            ("title", self.title.as_str().into()),
        ]);
        if self.text != self.block {
            table.insert(TEXT, self.text.as_str().into());
        }
        if let Some(title) = &self.own_title {
            table.insert(OWN_TITLE, title.as_str().into());
        }
        if self.include_chart {
            table.insert(INCLUDE_CHART, true.into());
        }
        table
    }
}

/// The title written in `block`, its spaces tidied.
pub(super) fn own_title(block: &Block) -> Option<String> {
    let title = block.body.displays.iter().find_map(|d| d.option("title"))?;
    let words: Vec<&str> = title.split_whitespace().collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// `ledger`'s choice in a `ui-prefs.toml`; `None` for none, or one that can't
/// be read.
fn read(text: &str, ledger: &str) -> Option<Choice> {
    let document = text.parse::<DocumentMut>().ok()?;
    let chosen = ledger_tables(&document, ledger).find_map(|mine| mine.get(KEY))?;
    Choice::from_toml(chosen.as_table_like()?)
}

/// `text` with `ledger`'s choice set, everything else kept as written.
fn write(text: &str, ledger: &str, choice: &Choice) -> Result<String, AppError> {
    let refuse = |what: &str| AppError::Conflict(format!("ui-prefs.toml {what}"));
    let implicit = || {
        let mut table = Table::new();
        table.set_implicit(true);
        Item::Table(table)
    };
    let mut document = text
        .parse::<DocumentMut>()
        .map_err(|_| refuse("is not valid TOML, so it is not overwritten"))?;
    document
        .entry(LEDGERS)
        .or_insert_with(implicit)
        .as_table_like_mut()
        .ok_or_else(|| refuse("has a `ledgers` that is not a table"))?
        .entry(ledger)
        .or_insert_with(implicit)
        .as_table_like_mut()
        .ok_or_else(|| refuse("has an entry for these books that is not a table"))?
        .insert(KEY, Item::Value(choice.to_toml().into()));
    Ok(document.to_string())
}

/// The choices this session keeps, by books.
#[derive(Debug, Default)]
pub(super) struct Kept(Mutex<HashMap<String, Choice>>);

impl Kept {
    pub fn clear(&self) {
        self.lock().clear();
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Choice>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The open books' choice.
pub(super) fn current(state: &AppState) -> Option<Choice> {
    let ledger = ui_prefs::ledger_id(state)?;
    let kept = state.custom_report().kept.lock().get(&ledger).cloned();
    if kept.is_some() || state.ui_prefs().is_browser() {
        return kept;
    }
    let (text, ledger) = ui_prefs::books_text(state).ok()??;
    read(&text, &ledger)
}

/// Remember `choice` for the open books: whether it was written to
/// `ui-prefs.toml`, or why it lasts only until Ledgeline quits.
pub(super) fn save(state: &AppState, choice: &Choice) -> Result<Option<String>, AppError> {
    let ledger = ui_prefs::ledger_id(state)
        .ok_or_else(|| AppError::Conflict("open a journal first".to_string()))?;
    let kept = &state.custom_report().kept;
    if state.ui_prefs().is_browser() {
        kept.lock().insert(ledger, choice.clone());
        return Ok(None);
    }
    match ui_prefs::edit_books_text(state, |text, ledger| write(text, ledger, choice)) {
        Ok(()) => {
            kept.lock().remove(&ledger);
            Ok(None)
        }
        Err(error) => {
            kept.lock().insert(ledger, choice.clone());
            Ok(Some(if state.protected_books().can_lock() {
                "nothing can be saved in these books.".to_string()
            } else {
                error.to_string()
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ledgeline_core::ui_prefs::ledger_key;

    use super::*;

    const BOOKS: &str = "/Users/me/books/main.journal";

    fn choice() -> Choice {
        Choice {
            file: "reports/spending.md".to_string(),
            block: "top-payees".to_string(),
            text: "lr-0b6e41aa".to_string(),
            index: 2,
            others: vec!["lr-1f0c22ab".to_string(), "lr-rent".to_string()],
            title: "Top \"payees\"".to_string(),
            own_title: Some("Top \"payees\"".to_string()),
            include_chart: false,
        }
    }

    #[test]
    fn a_choice_is_kept_for_its_own_books_beside_everything_else() {
        let before = "# mine\ntheme = \"nord\" # dark\n\n[ledgers.\"/other.journal\"]\nlastProjectionId = \"a\"\n";
        let after = write(before, BOOKS, &choice()).expect("writes");
        assert!(after.starts_with(before), "{after}");
        assert_eq!(read(&after, BOOKS), Some(choice()));
        assert_eq!(read(&after, "/other.journal"), None);
        // Another choice replaces it, and an empty file takes one too.
        assert!(!after.contains("includeChart"), "off is the default");
        let next = Choice {
            index: 0,
            include_chart: true,
            ..choice()
        };
        let again = write(&after, BOOKS, &next).expect("writes");
        assert_eq!(read(&again, BOOKS), Some(next));
        assert_eq!(again.matches(KEY).count(), 1);
        let fresh = write("", BOOKS, &choice()).expect("writes");
        assert!(
            fresh.starts_with(&format!("[ledgers.\"{BOOKS}\"]\ncustomReport = {{ file = ")),
            "{fresh}"
        );
    }

    /// Windows' `canonicalize` answers `\\?\C:\…`: the settings file never
    /// says it, and what an earlier version wrote under it is still found.
    #[test]
    fn on_windows_a_choice_is_kept_under_the_plain_path() {
        let books = ledger_key(Path::new(r"\\?\C:\Books\main.journal"));
        let text = write("", &books, &choice()).expect("writes");
        assert!(!text.contains(r"\\?\"), "{text}");
        assert_eq!(read(&text, r"C:\Books\main.journal"), Some(choice()));

        let before = write("", r"\\?\C:\Books\main.journal", &choice()).expect("writes");
        assert_eq!(read(&before, &books), Some(choice()));
        let next = Choice {
            index: 0,
            ..choice()
        };
        let after = write(&before, &books, &next).expect("writes");
        assert_eq!(read(&after, &books), Some(next));
    }

    #[test]
    fn what_a_person_broke_is_no_choice_and_is_not_overwritten() {
        for text in [
            "",
            "not toml",
            "ledgers = 3\n",
            "[ledgers.\"/Users/me/books/main.journal\"]\ncustomReport = \"x.md\"\n",
            "[ledgers.\"/Users/me/books/main.journal\"]\ncustomReport = { file = \"x.md\" }\n",
        ] {
            assert_eq!(read(text, BOOKS), None, "{text}");
        }
        assert!(write("not toml", BOOKS, &choice()).is_err());
        assert!(write("ledgers = 3\n", BOOKS, &choice()).is_err());
    }
}
