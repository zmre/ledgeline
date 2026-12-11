//! The words the invoicer recognizes (ARCHITECTURE §3.8): column headers,
//! total-row labels and the rest, read from `ledgeline.toml
//! [invoicer.words]`. Setting a key replaces that key's whole default list;
//! the first entry of a list is the word the invoicer writes.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// A non-empty list of words, matched case-insensitively with runs of
/// whitespace treated as one space.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "Vec<String>")]
pub struct WordList(Vec<String>);

impl TryFrom<Vec<String>> for WordList {
    type Error = String;

    fn try_from(words: Vec<String>) -> Result<Self, Self::Error> {
        if words.is_empty() {
            return Err("a word list may not be empty: its first entry is the word written".into());
        }
        if words.iter().any(|word| word.trim().is_empty()) {
            return Err("a word list may not contain a blank word".into());
        }
        Ok(Self(words))
    }
}

impl WordList {
    fn of(words: &[&str]) -> Self {
        Self(words.iter().map(|w| (*w).to_string()).collect())
    }

    /// The word the invoicer writes.
    #[must_use]
    pub fn first(&self) -> &str {
        // Construction guarantees at least one word.
        self.0.first().map_or("", String::as_str)
    }

    /// All the words, in preference order.
    #[must_use]
    pub fn words(&self) -> &[String] {
        &self.0
    }

    /// Whether `text` is one of the words.
    #[must_use]
    pub fn matches(&self, text: &str) -> bool {
        self.0.iter().any(|word| same_word(word, text))
    }
}

/// Case-insensitive, whitespace-collapsing comparison, without allocating:
/// it runs on every cell of every row.
#[must_use]
pub fn same_word(a: &str, b: &str) -> bool {
    fn folded(text: &str) -> impl Iterator<Item = char> + '_ {
        text.split_whitespace()
            .enumerate()
            .flat_map(|(i, word)| (i > 0).then_some(' ').into_iter().chain(word.chars()))
            .flat_map(char::to_lowercase)
    }
    folded(a).eq(folded(b))
}

/// The recognized-word settings.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Words {
    /// Description column headers.
    pub description: WordList,
    /// Quantity column headers.
    pub quantity: WordList,
    /// Rate column headers.
    pub rate: WordList,
    /// Amount column headers.
    pub amount: WordList,
    /// Date column headers.
    pub date: WordList,
    /// Unit column headers.
    pub unit: WordList,
    /// Item-code (catalog key) column headers.
    pub item: WordList,
    /// Total rows the editor writes mid-table.
    pub subtotal: WordList,
    /// Final total rows; the first is the one the editor writes last.
    pub total: WordList,
    /// The label of an "apply deposit" row.
    pub deposit: WordList,
    /// The default label of a tax row.
    pub tax: WordList,
    /// The tag that marks a contact as a customer.
    pub customer_tag: String,
    /// Email and address labels, in preference order.
    pub billing_labels: WordList,
}

impl Default for Words {
    fn default() -> Self {
        Self {
            description: WordList::of(&["Description", "Item", "Service", "Product"]),
            quantity: WordList::of(&["Qty", "Quantity", "Hours", "Units"]),
            rate: WordList::of(&["Rate", "Price", "Unit price", "Unit cost"]),
            amount: WordList::of(&["Amount", "Total", "Line total"]),
            date: WordList::of(&["Date", "Service date"]),
            unit: WordList::of(&["Unit"]),
            item: WordList::of(&["Code", "SKU"]),
            subtotal: WordList::of(&["Subtotal"]),
            total: WordList::of(&[
                "Total due",
                "Total",
                "Balance due",
                "Amount due",
                "Grand total",
            ]),
            deposit: WordList::of(&["Less deposit"]),
            tax: WordList::of(&["Sales tax"]),
            customer_tag: "customer".to_string(),
            billing_labels: WordList::of(&["billing", "work"]),
        }
    }
}

/// Why `[invoicer.words]` could not be read.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WordsError {
    /// The file is not TOML, or the table has a bad or unknown key.
    #[error("ledgeline.toml [invoicer.words]: {0}")]
    Invalid(String),
}

impl Words {
    /// The words from a whole `ledgeline.toml`'s text: the defaults, with
    /// each key `[invoicer.words]` sets replacing its list.
    ///
    /// # Errors
    /// [`WordsError::Invalid`] for TOML that doesn't parse, an unknown key,
    /// an empty list, or a blank `customer-tag`.
    pub fn from_ledgeline_toml(text: &str) -> Result<Self, WordsError> {
        let invalid = |e: &dyn std::fmt::Display| WordsError::Invalid(e.to_string());
        let doc: toml::Table = toml::from_str(text).map_err(|e| invalid(&e))?;
        let table = doc
            .get("invoicer")
            .and_then(|invoicer| invoicer.get("words"))
            .cloned();
        let words: Self = match table {
            None => Self::default(),
            Some(value) => value.try_into().map_err(|e| invalid(&e))?,
        };
        if words.customer_tag.trim().is_empty() {
            return Err(WordsError::Invalid("customer-tag may not be blank".into()));
        }
        Ok(words)
    }

    /// Whether `text` labels a total row: a subtotal word or a total word,
    /// also with a trailing colon or a parenthesized note (`Total:`,
    /// `Total due (USD)`).
    #[must_use]
    pub fn is_total_label(&self, text: &str) -> bool {
        self.total_label(text) == Some(LabelMatch::Exact)
    }

    /// How `text` reads as a total label: [`LabelMatch::Exact`] for a total
    /// word (after [`label_core`]), [`LabelMatch::Contains`] when a total word
    /// starts or ends it as a whole word (`Total for March`, `Invoice
    /// total`), `None` otherwise.
    #[must_use]
    pub fn total_label(&self, text: &str) -> Option<LabelMatch> {
        let core = label_core(text);
        let lists = [&self.subtotal, &self.total];
        if lists.iter().any(|list| list.matches(core)) {
            return Some(LabelMatch::Exact);
        }
        lists
            .iter()
            .flat_map(|list| list.words())
            .any(|word| starts_with_word(core, word) || ends_with_word(core, word))
            .then_some(LabelMatch::Contains)
    }

    /// Whether `text` begins with a deposit word as a whole word: `Less
    /// deposit (Invoice 104)`, `Less deposit: March`.
    #[must_use]
    pub fn is_deposit_label(&self, text: &str) -> bool {
        self.deposit
            .words()
            .iter()
            .any(|word| starts_with_word(text.trim(), word))
    }
}

/// How a label matched a word list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelMatch {
    /// One of the words, give or take a trailing colon or `(…)` note.
    Exact,
    /// A word at the start or end of a longer label.
    Contains,
}

/// A label without what doesn't change which word it is: surrounding space,
/// trailing colons, and one trailing parenthesized note (`Total (USD):`).
#[must_use]
pub fn label_core(text: &str) -> &str {
    fn strip(t: &str) -> &str {
        t.trim().trim_end_matches(':').trim_end()
    }
    let text = strip(text);
    let without_note = text
        .strip_suffix(')')
        .and_then(|inner| inner.rfind('(').map(|open| &text[..open]))
        .filter(|rest| !rest.trim().is_empty());
    strip(without_note.unwrap_or(text))
}

/// Whether `text` starts with `word` as a whole word: the same words (as
/// [`same_word`] compares them), the last one followed by the end or by a
/// character that can't continue a word (`Total:`, `deposit(Invoice 104)`).
fn starts_with_word(text: &str, word: &str) -> bool {
    let want: Vec<&str> = word.split_whitespace().collect();
    let have: Vec<&str> = text.split_whitespace().collect();
    let Some((last_wanted, leading)) = want.split_last() else {
        return false;
    };
    if have.len() < want.len() || !have.iter().zip(leading).all(|(a, b)| same_word(a, b)) {
        return false;
    }
    let last = have[leading.len()].to_lowercase();
    last.strip_prefix(&last_wanted.to_lowercase())
        .is_some_and(|rest| rest.chars().next().is_none_or(|c| !c.is_alphanumeric()))
}

/// Whether `text` ends with `word` as a whole word (`Grand total`).
fn ends_with_word(text: &str, word: &str) -> bool {
    let wanted = word.split_whitespace().count();
    let words: Vec<&str> = text.split_whitespace().collect();
    words.len() > wanted && same_word(&words[words.len() - wanted..].join(" "), word)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_ignores_case_and_whitespace_runs() {
        assert!(same_word("Unit  price", "unit price"));
        assert!(same_word(" TOTAL DUE ", "Total due"));
        assert!(!same_word("Unit", "Unit price"));
        assert!(same_word("ÜBERSICHT", "übersicht"));
    }

    #[test]
    fn a_set_key_replaces_its_list_and_the_rest_default() {
        let words = Words::from_ledgeline_toml(
            "[ui]\ntheme = \"x\"\n[invoicer.words]\nquantity = [\"Menge\"]\n",
        )
        .expect("reads");
        assert_eq!(words.quantity.words(), ["Menge"]);
        assert!(!words.quantity.matches("Qty"));
        assert_eq!(words.rate, Words::default().rate);
    }

    #[test]
    fn no_table_is_the_defaults() {
        assert_eq!(
            Words::from_ledgeline_toml("").expect("reads"),
            Words::default()
        );
    }

    #[test]
    fn bad_settings_are_rejected() {
        for text in [
            "[invoicer.words]\nquantity = []\n",
            "[invoicer.words]\nquantitiy = [\"Menge\"]\n",
            "[invoicer.words]\ncustomer-tag = \" \"\n",
            "[invoicer.words]\nrate = [\"\"]\n",
            "not toml = = =",
        ] {
            assert!(Words::from_ledgeline_toml(text).is_err(), "{text}");
        }
    }

    #[test]
    fn total_labels_tolerate_colons_notes_and_longer_labels() {
        let words = Words::default();
        for label in [
            "Total",
            "Total:",
            "Total due:",
            "Total (USD)",
            "TOTAL (USD):",
            "Grand total",
            "Subtotal",
        ] {
            assert_eq!(words.total_label(label), Some(LabelMatch::Exact), "{label}");
            assert!(words.is_total_label(label), "{label}");
        }
        for label in ["Total for March", "Invoice total", "Subtotal, services"] {
            assert_eq!(
                words.total_label(label),
                Some(LabelMatch::Contains),
                "{label}"
            );
            assert!(!words.is_total_label(label), "{label}");
        }
        for label in ["Totally new widget", "Design", "(USD)", "Subtotals review"] {
            assert_eq!(words.total_label(label), None, "{label}");
        }
    }

    #[test]
    fn deposit_labels_start_with_a_deposit_word() {
        let words = Words::default();
        assert!(words.is_deposit_label("Less deposit (Invoice 104)"));
        assert!(words.is_deposit_label("less  deposit"));
        assert!(words.is_deposit_label("Less deposit: March"));
        assert!(!words.is_deposit_label("Less deposited"));
        assert!(!words.is_deposit_label("Deposit"));
    }
}
