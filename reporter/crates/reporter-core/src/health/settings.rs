//! The `[health]` table of `ledgeline.toml`: what setup chose. It travels with
//! the books, so any device can see where the data goes and which one writes.
//!
//! ```toml
//! [health]
//! folder = "health"                # beside this file
//! journal = "2026.journal"         # the one that includes it
//! data = ["steps", "exercise"]
//! units = "us"                     # or "metric"
//! start = 2026-01-01
//! writer = "iPhone 4F6C"           # the one device that writes
//! feed = "include"                 # or "import"
//! ```

use ledgeline_core::vault::VaultPath;
use toml_edit::{Array, DocumentMut, Item, Table, value};

use super::HealthError;
use super::data::{DATA, Units};
use super::rows::is_day;

/// The table.
pub const TABLE: &str = "health";

/// The header of a `ledgeline.toml` setup creates.
pub(super) const HEADER: &str = concat!(
    "# Ledgeline settings for these books. [health] says where Ledgeline Reporter\n",
    "# writes Apple Health data. Docs: \"Settings files\".\n",
    "\n",
);

/// How the rows get into the books. Never both: every day would count twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Feed {
    /// The health journal includes the CSVs, so today's row counts and moves.
    #[default]
    Include,
    /// Ledgeline's sync imports them, once each: the app writes only days that
    /// have settled.
    Import,
}

impl Feed {
    const fn name(self) -> &'static str {
        match self {
            Self::Include => "include",
            Self::Import => "import",
        }
    }
}

/// What `[health]` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The folder, relative to `ledgeline.toml`'s.
    pub folder: String,
    /// The journal that includes it, relative to `ledgeline.toml`'s folder.
    pub journal: String,
    /// The [`super::DataType`]s written, in their own order.
    pub data: Vec<&'static str>,
    pub units: Units,
    /// The first day read, `YYYY-MM-DD`.
    pub start: String,
    /// The device that writes.
    pub writer: String,
    pub feed: Feed,
}

/// `ids` in [`DATA`]'s order, once each, and those it doesn't have.
pub(super) fn known(ids: &[String]) -> (Vec<&'static str>, Vec<&str>) {
    let known = DATA
        .iter()
        .map(|d| d.id)
        .filter(|id| ids.iter().any(|asked| asked == id))
        .collect();
    let unknown = ids
        .iter()
        .map(String::as_str)
        .filter(|id| !DATA.iter().any(|d| d.id == *id))
        .collect();
    (known, unknown)
}

impl Settings {
    /// `None` without the table. A choice this version doesn't know is left
    /// out: a newer app may have written it.
    ///
    /// # Errors
    /// [`HealthError::Settings`] naming the key that can't be read. The books
    /// may come from someone else, so a path that leaves them is one.
    pub fn read(document: &DocumentMut) -> Result<Option<Self>, HealthError> {
        let Some(item) = document.get(TABLE) else {
            return Ok(None);
        };
        let bad = |key: &str| HealthError::Settings(format!("`{key}` in [health]"));
        let table = item
            .as_table_like()
            .ok_or_else(|| HealthError::Settings("[health] is not a table".into()))?;
        let text = |key: &str| {
            table
                .get(key)
                .and_then(Item::as_str)
                .map(str::to_string)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| bad(key))
        };
        let path = |key: &str| {
            let text = text(key)?;
            match VaultPath::new(&text) {
                Ok(path) if !path.is_root() => Ok(path.to_string()),
                _ => Err(bad(key)),
            }
        };
        let data: Vec<String> = table
            .get("data")
            .and_then(Item::as_array)
            .ok_or_else(|| bad("data"))?
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        let start = table
            .get("start")
            .and_then(|v| {
                v.as_datetime()
                    .map(ToString::to_string)
                    .or_else(|| v.as_str().map(str::to_string))
            })
            .filter(|day| is_day(day))
            .ok_or_else(|| bad("start"))?;
        Ok(Some(Self {
            folder: path("folder")?,
            journal: path("journal")?,
            data: known(&data).0,
            units: Units::parse(&text("units")?).ok_or_else(|| bad("units"))?,
            start,
            writer: text("writer")?,
            feed: match table.get("feed").map(Item::as_str) {
                None => Feed::default(),
                Some(name) => [Feed::Include, Feed::Import]
                    .into_iter()
                    .find(|feed| Some(feed.name()) == name)
                    .ok_or_else(|| bad("feed"))?,
            },
        }))
    }

    /// Write the table, keeping its other keys and comments.
    pub(super) fn write(&self, document: &mut DocumentMut) -> Result<(), HealthError> {
        let table = document
            .entry(TABLE)
            .or_insert_with(|| Item::Table(Table::new()))
            .as_table_like_mut()
            .ok_or_else(|| HealthError::Settings("[health] is not a table".into()))?;
        let start = self
            .start
            .parse::<toml_edit::Datetime>()
            .map_err(|_| HealthError::Settings("`start` in [health]".into()))?;
        let mut set = |key: &str, new: toml_edit::Value| match table.get_mut(key) {
            Some(Item::Value(old)) => {
                let decor = old.decor().clone();
                *old = new;
                *old.decor_mut() = decor;
            }
            _ => {
                table.insert(key, value(new));
            }
        };
        set("folder", self.folder.as_str().into());
        set("journal", self.journal.as_str().into());
        set("data", self.data.iter().copied().collect::<Array>().into());
        set("units", self.units.name().into());
        set("start", start.into());
        set("writer", self.writer.as_str().into());
        set("feed", self.feed.name().into());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "# mine\n[ui]\ntheme = \"dark\"\n\n[health]\nfolder = \"health\" # here\njournal = \"main.journal\"\ndata = [\"sleep\", \"steps\", \"mind_reading\"]\nunits = \"us\"\nstart = 2026-01-01\nwriter = \"iPhone 1\"\nnote = 3\n";

    fn read(text: &str) -> Result<Option<Settings>, HealthError> {
        Settings::read(&text.parse().expect("toml"))
    }

    #[test]
    fn is_read_and_written_back_with_everything_else_kept() {
        let mut settings = read(TEXT).expect("reads").expect("there");
        assert_eq!(settings.data, ["steps", "sleep"]);
        assert_eq!(settings.start, "2026-01-01");
        settings.writer = "iPad 2".into();
        let mut document: DocumentMut = TEXT.parse().expect("toml");
        settings.write(&mut document).expect("writes");
        let after = document.to_string();
        assert!(after.contains("folder = \"health\" # here\n"), "{after}");
        assert_eq!(settings.feed, Feed::Include, "as before there was a choice");
        assert!(
            after.contains("writer = \"iPad 2\"\nnote = 3\nfeed = \"include\"\n"),
            "{after}"
        );
        assert!(after.starts_with("# mine\n[ui]\ntheme = \"dark\"\n"));
        assert_eq!(read(&after).expect("reads"), Some(settings));
    }

    #[test]
    fn a_file_without_the_table_says_nothing() {
        assert_eq!(read("[ui]\n").expect("reads"), None);
    }

    #[test]
    fn a_path_out_of_the_books_is_refused() {
        for bad in ["../elsewhere", "/tmp/x", "a/../../b", "."] {
            let text = TEXT.replace("folder = \"health\"", &format!("folder = \"{bad}\""));
            assert!(read(&text).is_err(), "{bad}");
            let text = TEXT.replace("\"main.journal\"", &format!("\"{bad}\""));
            assert!(read(&text).is_err(), "{bad}");
        }
        assert!(read(&TEXT.replace("2026-01-01", "\"soon\"")).is_err());
        assert!(read(&format!("{TEXT}feed = \"both\"\n")).is_err());
        assert!(read("health = 3\n").is_err());
    }
}
