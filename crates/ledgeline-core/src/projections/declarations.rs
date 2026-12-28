//! What a scenario file declares for itself: its `account` directives, its
//! `commodity` and `D` formats and its `decimal-mark`.
//!
//! hledger reads each `-f` file under its own directives, so a scenario's
//! amounts, its `=` rules' `tag:` queries and its accounts' types all depend
//! on them. They travel with the [`Scenario`](super::Scenario) wherever it is
//! run, rendered or saved, as the directives' own text ([`Declarations::text`])
//! when it crosses the wire.
//!
//! What crosses between the files and what doesn't (hledger 2.0.99, two `-f`
//! files): an account's `type:` applies in both, whichever declares it. Its
//! other tags reach only its own file's postings, and so only its own file's
//! `=` rules. Number formats stay in their own file; Ledgeline lends a
//! scenario the main journal's and writes them into it at a save.

use std::collections::{BTreeMap, BTreeSet};

use crate::display::commodity_directive;
use crate::export::journal::account_directive;
use crate::model::{AccountDeclaration, AmountStyle, Commodity, Journal, ReadUnder};
use crate::parse;
use crate::projections::serialize::SerializeError;
use crate::reports::account_types::{
    ACCOUNT_TYPE_TAG, AccountType, account_decls_from, declared_types,
};

/// The directives [`Declarations::text`] writes and [`Declarations::from_text`]
/// accepts.
const DIRECTIVES: &[&str] = &["account", "commodity", "D", "decimal-mark"];

/// The name the text is parsed under. It never includes anything, so nothing
/// resolves against it.
const SOURCE: &str = "declarations.journal";

/// A scenario file's own declarations. Empty for a seed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Declarations {
    /// Its `account` directives, an `include`d file's among them.
    pub accounts: Vec<AccountDeclaration>,
    /// Its number formats, as they stand at the end of the file.
    pub formats: ReadUnder,
}

impl Declarations {
    /// What `journal`, a scenario file parsed on its own, declares.
    #[must_use]
    pub fn of(journal: &Journal) -> Self {
        Self {
            accounts: journal.accounts.clone(),
            formats: ReadUnder {
                commodity_styles: journal.commodity_styles.as_slice().into(),
                decimal_mark: journal.decimal_mark,
                default_commodity: journal.default_commodity.clone(),
            },
        }
    }

    /// Read back [`Self::text`].
    ///
    /// Only those directives and their comments are accepted: this text comes
    /// from a client, and an `include` in it would read a file.
    ///
    /// # Errors
    /// [`SerializeError::Invalid`] for any other line, or a directive that
    /// does not read.
    pub fn from_text(text: &str) -> Result<Self, SerializeError> {
        let accepted = |line: &str| {
            let keyword = line.split([' ', '\t']).next().unwrap_or_default();
            line.trim().is_empty()
                || DIRECTIVES.contains(&keyword)
                || (line.starts_with([' ', '\t']) && line.trim_start().starts_with(';'))
        };
        if let Some(line) = text.lines().find(|line| !accepted(line)) {
            return Err(SerializeError::Invalid(format!(
                "`{line}` is not one of a scenario's own declarations"
            )));
        }
        parse::parse_journal(text, SOURCE)
            .map(|journal| Self::of(&journal))
            .map_err(|error| {
                SerializeError::Invalid(format!(
                    "the scenario's declarations could not be read: {error}"
                ))
            })
    }

    /// The directives as hledger text, one per account and format, each line
    /// ending in `\n`. Empty when there are none.
    #[must_use]
    pub fn text(&self) -> String {
        self.text_with(|_| true)
    }

    /// [`Self::text`], leaving out the format of every commodity not in `used`.
    pub(super) fn text_for(&self, used: &BTreeSet<&str>) -> String {
        self.text_with(|commodity| used.contains(commodity))
    }

    fn text_with(&self, keep: impl Fn(&str) -> bool) -> String {
        let ReadUnder {
            commodity_styles,
            decimal_mark,
            default_commodity,
        } = &self.formats;
        // The formats come first: each states both its marks, so none is
        // read by the `decimal-mark` that follows.
        let formats = commodity_styles
            .iter()
            .filter(|(commodity, _)| keep(&commodity.0))
            .map(|(commodity, style)| {
                let directive = commodity_directive(&commodity.0, style);
                let line = if default_commodity.as_ref() == Some(commodity) {
                    directive.replacen("commodity", "D", 1)
                } else {
                    directive
                };
                format!("{line}\n")
            });
        let mark = decimal_mark.map(|mark| format!("decimal-mark {mark}\n"));
        formats
            .chain(mark)
            .chain(self.accounts.iter().map(account_directive))
            .collect()
    }

    /// These declarations, plus `type: X` for each account of `types` they
    /// give no type.
    ///
    /// # Errors
    /// As [`Self::from_text`], and for an account name no directive can hold.
    pub fn with_types(self, types: &BTreeMap<String, AccountType>) -> Result<Self, SerializeError> {
        let own = self.types();
        let mut missing = types
            .iter()
            .filter(|(account, _)| !own.contains_key(*account))
            .peekable();
        if missing.peek().is_none() {
            return Ok(self);
        }
        let mut text = self.text();
        for (account, ty) in missing {
            super::serialize::check_account(account)?;
            text.push_str(&super::serialize::account_of_type(account, *ty));
            text.push('\n');
        }
        Self::from_text(&text)
    }

    /// These declarations without the accounts `main`, the main journal's own
    /// directives, declares the same way.
    ///
    /// An account's type reaches a scenario from the main journal anyway, so
    /// repeating it says nothing. Its other tags do not, and a scenario with
    /// `=` rules (`has_rules`) may query them, so there they stay.
    #[must_use]
    pub fn beyond(&self, main: &[AccountDeclaration], has_rules: bool) -> Self {
        let main: BTreeMap<&str, &AccountDeclaration> = main
            .iter()
            .map(|account| (account.name.0.as_str(), account))
            .collect();
        let only_typed = |account: &AccountDeclaration| {
            account
                .tags
                .iter()
                .all(|(name, _)| name == ACCOUNT_TYPE_TAG)
        };
        Self {
            accounts: self
                .accounts
                .iter()
                .filter(|account| {
                    main.get(account.name.0.as_str())
                        .is_none_or(|known| known.tags != account.tags)
                        || (has_rules && !only_typed(account))
                })
                .cloned()
                .collect(),
            formats: self.formats.clone(),
        }
    }

    /// The account types they declare.
    #[must_use]
    pub fn types(&self) -> BTreeMap<String, AccountType> {
        declared_types(&account_decls_from(&self.accounts))
    }

    /// Whether an account is declared here.
    pub(super) fn declares_account(&self, account: &str) -> bool {
        self.accounts.iter().any(|decl| decl.name.0 == account)
    }

    /// The formats an amount of the scenario is read under, beside a main
    /// journal that lends it `inherited`: what
    /// [`parse::parse_journal_with_styles`] reads the whole file under, for a
    /// text read apart from it ([`parse::JournalStyles::under`]).
    ///
    /// The scenario's own formats win. Its own `decimal-mark` does too: it
    /// says how every amount in the file is written, so then nothing is lent.
    #[must_use]
    pub fn styles(&self, inherited: &[(Commodity, AmountStyle)]) -> ReadUnder {
        let lent = if self.formats.decimal_mark.is_some() {
            &[]
        } else {
            inherited
        };
        ReadUnder {
            commodity_styles: lent
                .iter()
                .chain(self.formats.commodity_styles.iter())
                .cloned()
                .collect(),
            ..self.formats.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declared_by(text: &str) -> Declarations {
        Declarations::of(&parse::parse_journal(text, SOURCE).expect("it parses"))
    }

    #[test]
    fn the_text_reads_back_as_the_same_declarations() {
        for text in [
            "",
            "commodity $1,000.00\ncommodity 1.000,00 EUR\n",
            "commodity 1.000, JPY\n",
            "commodity \"VTI 500\" 1,000.00\n",
            "D $1,000.00\n",
            "commodity $1,000.00\ndecimal-mark ,\n",
            "account hmrc:paye  ; type: L, taxable: yes\naccount gigs\n  ; type: R\n",
        ] {
            let declares = declared_by(text);
            let written = declares.text();
            let again = Declarations::from_text(&written)
                .unwrap_or_else(|error| panic!("{written}: {error}"));
            assert_eq!(again.text(), written, "{text}");
            assert_eq!(again.formats, declares.formats, "{written}");
            assert_eq!(again.types(), declares.types(), "{written}");
            let tags = |of: &Declarations| -> Vec<_> {
                of.accounts
                    .iter()
                    .map(|account| account.tags.clone())
                    .collect()
            };
            assert_eq!(tags(&again), tags(&declares), "{written}");
        }
    }

    #[test]
    fn only_declarations_are_accepted() {
        for text in [
            "include /etc/hosts\n",
            "account a\n  include /etc/hosts\n",
            "2026-01-01 x\n    a  $1\n    b\n",
            "P 2026-01-01 EUR $1\n",
            "alias a = b\n",
            "comment\naccount a\n",
        ] {
            assert!(Declarations::from_text(text).is_err(), "{text}");
        }
    }

    #[test]
    fn what_the_main_journal_says_the_same_way_is_dropped() {
        let main = declared_by("account a  ; type: A\naccount b  ; type: X, taxable:\n").accounts;
        let own = declared_by(
            "account a  ; type: A\naccount b  ; type: X, taxable:\naccount c\naccount d  ; type: A\n",
        );
        let names = |of: Declarations| -> Vec<String> {
            of.accounts
                .into_iter()
                .map(|account| account.name.0)
                .collect()
        };
        assert_eq!(names(own.beyond(&main, false)), ["c", "d"]);
        // A rule may query `b`'s other tag, which the main journal can't lend.
        assert_eq!(names(own.beyond(&main, true)), ["b", "c", "d"]);
    }
}
