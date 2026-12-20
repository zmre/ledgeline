//! hledger's `check` command without hledger: what `hledger check`, `hledger
//! check accounts` and `hledger check commodities` answer, worked out from
//! the parsed journal, for a host with no hledger to run (the iOS apps).
//!
//! hledger stays the reference. `tests/native_check.rs` holds these answers
//! to hledger's over the invented fixtures in `fixtures/native-check/`, whose
//! verdicts `scripts/gen-native-check-golden.sh` captures from hledger. Every
//! rule below was settled there, on hledger 2.0.99, and is noted beside the
//! code that follows it.
//!
//! # What the commands run
//!
//! `hledger check` runs the default checks, in this order, and reports only
//! the first problem:
//!
//! 1. **parseable**: what hledger refuses to read ([`FindingKind::Strict`]
//!    findings, and `type:` tags it doesn't know).
//! 2. **autobalanced**: every entry balances
//!    ([`crate::parse::check_transaction_balances`]).
//! 3. **lots**: lot tracking's errors ([`FindingKind::Lots`]).
//! 4. **assertions**: balance assertions, then `assert` directives.
//!
//! `check accounts` and `check commodities` run those first and then their own
//! check, so a journal failing a default check fails all three with the same
//! problem. Naming a check runs it; `-s` isn't needed (it would add
//! `balanced`, `accounts` and `commodities` to every command).
//!
//! The journal is read as hledger reads it ([`crate::pipeline::processed`],
//! without `--auto`): no auto postings and no forecast, so neither `=` nor `~`
//! rules are balanced or checked for accounts and commodities.
//!
//! # Refusing, not guessing
//!
//! Where Ledgeline can't give hledger's answer exactly, a command answers
//! [`Outcome::Unchecked`] with the reason, never a pass: CSV data included
//! into the journal (hledger converts and checks it, Ledgeline doesn't read
//! it), balance assertions on an account time entries post to, `assert`
//! directives beside time entries, and what
//! [`crate::assert_rules::check_assert_rules`] can't evaluate. A command whose
//! undecided check is followed by a certain failure still fails: hledger fails
//! it either way.
//!
//! # Where a problem is
//!
//! The file and line hledger names, where Ledgeline knows it: an entry's first
//! line for a balancing problem, the assertion's line, the directive's line,
//! and a posting's own line for an undeclared account or commodity, found in
//! the file's text through [`Sources`]. Two are known to differ: a lot error
//! is named at its entry's first line (hledger names the posting), and a
//! timedot entry at its date line (hledger names the entry's own line).

use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::assert_rules::{AssertOutcome, check_assert_rules};
use crate::assertions::check_balance_assertions;
use crate::model::{Amount, Commodity, FindingKind, Journal, ParseFinding, Posting, Transaction};
use crate::parse::check_transaction_balances;

/// One of the three `hledger check` commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Command {
    /// `hledger check`: the default checks.
    Check,
    /// `hledger check accounts`: the default checks, then every account used
    /// is declared.
    Accounts,
    /// `hledger check commodities`: the default checks, then every commodity
    /// used is declared.
    Commodities,
}

impl Command {
    /// All three, in the order they are listed.
    pub const ALL: [Self; 3] = [Self::Check, Self::Accounts, Self::Commodities];

    /// The arguments after `hledger` that run the same command.
    #[must_use]
    pub fn args(self) -> &'static [&'static str] {
        match self {
            Self::Check => &["check"],
            Self::Accounts => &["check", "accounts"],
            Self::Commodities => &["check", "commodities"],
        }
    }
}

/// The check that found a problem, by hledger's name for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stage {
    /// hledger refuses to read the journal.
    Parseable,
    /// An entry doesn't balance.
    Autobalanced,
    /// A lot entry is invalid.
    Lots,
    /// A balance assertion or an `assert` directive fails.
    Assertions,
    /// An account is used but not declared.
    Accounts,
    /// A commodity is used but not declared.
    Commodities,
}

impl Stage {
    /// hledger's name for the check.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Parseable => "parseable",
            Self::Autobalanced => "autobalanced",
            Self::Lots => "lots",
            Self::Assertions => "assertions",
            Self::Accounts => "accounts",
            Self::Commodities => "commodities",
        }
    }
}

/// The first problem a command found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// Which check found it.
    pub stage: Stage,
    /// The file it is in, as the journal records it.
    pub file: PathBuf,
    /// Its 1-based line, when Ledgeline can tell (a price's line needs the
    /// file's text, see [`Sources`]).
    pub line: Option<u32>,
    /// What is wrong, naming the account or commodity, hledger-style.
    pub message: String,
}

impl Problem {
    fn at(stage: Stage, file: &Path, line: Option<u32>, message: String) -> Self {
        Self {
            stage,
            file: file.to_path_buf(),
            line,
            message,
        }
    }

    fn finding(stage: Stage, finding: &ParseFinding) -> Self {
        Self::at(
            stage,
            &finding.source_file,
            Some(finding.line),
            finding.message.clone(),
        )
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(f, "{}:{line}: {}", self.file.display(), self.message),
            None => write!(f, "{}: {}", self.file.display(), self.message),
        }
    }
}

/// What one command answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// hledger would exit 0.
    Pass,
    /// hledger would fail, on this problem.
    Fail(Problem),
    /// Ledgeline can't give hledger's answer, for this reason.
    Unchecked(String),
}

impl Outcome {
    /// This check, then `next`, as hledger runs its checks: in order, stopping
    /// at the first failure. An undecided check doesn't hide a later failure,
    /// since hledger fails the command either way.
    fn then(self, next: impl FnOnce() -> Self) -> Self {
        match self {
            Self::Fail(_) => self,
            Self::Pass => next(),
            Self::Unchecked(why) => match next() {
                failed @ Self::Fail(_) => failed,
                Self::Pass | Self::Unchecked(_) => Self::Unchecked(why),
            },
        }
    }

    fn failing(problem: Option<Problem>) -> Self {
        problem.map_or(Self::Pass, Self::Fail)
    }
}

/// The books' text, for naming a posting's or a price's own line: the model
/// keeps each entry's lines, not each posting's.
pub trait Sources {
    /// The current text of `file`, a path as the journal records it
    /// ([`Transaction::source_file`]), or `None` if there is none to give.
    fn text(&self, file: &Path) -> Option<String>;
}

/// No text: a posting's problem is named at its entry's first line, and a
/// price's without a line.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoSources;

impl Sources for NoSources {
    fn text(&self, _file: &Path) -> Option<String> {
        None
    }
}

/// What the three commands answer for one journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdicts {
    /// `hledger check`.
    pub check: Outcome,
    /// `hledger check accounts`.
    pub accounts: Outcome,
    /// `hledger check commodities`.
    pub commodities: Outcome,
}

impl Verdicts {
    /// The answer for `command`.
    #[must_use]
    pub fn get(&self, command: Command) -> &Outcome {
        match command {
            Command::Check => &self.check,
            Command::Accounts => &self.accounts,
            Command::Commodities => &self.commodities,
        }
    }
}

/// What `hledger check`, `check accounts` and `check commodities` answer for
/// `raw`, the journal as the parser read it. `today` (ISO) resolves the
/// relative dates of `assert` directives, as hledger's clock would; `sources`
/// gives the files' text, so a problem can be named at its own line.
#[must_use]
pub fn check_journal(raw: &Arc<Journal>, today: &str, sources: &dyn Sources) -> Verdicts {
    // hledger converts an included CSV file through its rules and checks the
    // entries it makes like any other (an undeclared account in them fails
    // `check accounts`). Ledgeline doesn't read them, so no answer is exact.
    if let Some(csv) = raw
        .findings
        .iter()
        .find(|finding| finding.kind == FindingKind::CsvInclude)
    {
        let why = Outcome::Unchecked(format!(
            "{}:{}: hledger reads the CSV data included here and checks it too, and Ledgeline \
             doesn't read it",
            csv.source_file.display(),
            csv.line
        ));
        return Verdicts {
            check: why.clone(),
            accounts: why.clone(),
            commodities: why,
        };
    }
    let journal = crate::pipeline::processed(raw, false);
    let lines = Lines { sources };
    let defaults = read_checks(&journal, today);
    Verdicts {
        accounts: defaults.clone().then(|| accounts(&journal, &lines)),
        commodities: defaults.clone().then(|| commodities(&journal, &lines)),
        check: defaults,
    }
}

// ---------------------------------------------------------------------------
// The default checks
// ---------------------------------------------------------------------------

/// hledger's default checks, which it runs on every read (so every report
/// command refuses a journal that fails one): parse errors first, then
/// unbalanced entries (all of them, before any lot error, whatever their
/// order in the file), then lot errors (before any assertion), then balance
/// assertions and `assert` directives. `journal` is processed
/// ([`crate::pipeline::processed`]); time entries count toward assertions
/// only once they are among its transactions.
#[must_use]
pub fn read_checks(journal: &Journal, today: &str) -> Outcome {
    parseable(journal)
        .then(|| autobalanced(journal))
        .then(|| lots(journal))
        .then(|| balance_assertions(journal))
        .then(|| assert_directives(journal, today))
}

/// Every `type:` code hledger reads, lowercased: it compares without case,
/// takes these letters and these words, and refuses the journal for any
/// other value, an empty one included. Ledgeline also reads plurals and
/// `income` ([`crate::reports::account_types::parse_account_type_tag`]);
/// hledger refuses `Assets`, `Expenses`, `Income` and the like.
const HLEDGER_TYPE_CODES: [&str; 21] = [
    "a",
    "l",
    "e",
    "r",
    "x",
    "c",
    "v",
    "g",
    "u",
    "m",
    "asset",
    "liability",
    "equity",
    "revenue",
    "expense",
    "cash",
    "conversion",
    "gain",
    "gains",
    "unrealisedgain",
    "imbalance",
];

fn parseable(journal: &Journal) -> Outcome {
    // A strict-syntax finding is a line hledger 2 refuses to read; the findings
    // are in the order the parser read them.
    let strict = journal
        .findings
        .iter()
        .find(|finding| finding.kind == FindingKind::Strict)
        .map(|finding| Problem::finding(Stage::Parseable, finding));
    Outcome::failing(strict.or_else(|| bad_type_code(journal)))
}

/// The first `account` directive whose `type:` tag hledger refuses. hledger
/// names the directive's own line, also for a tag on a comment line under it,
/// and names the repeat when a repeated declaration has it.
fn bad_type_code(journal: &Journal) -> Option<Problem> {
    let file_rank = |file: &Path| {
        journal
            .source_files
            .iter()
            .position(|known| known == file)
            .unwrap_or(usize::MAX)
    };
    journal
        .accounts
        .iter()
        .flat_map(crate::model::AccountDeclaration::directives)
        .filter_map(|directive| {
            // Each directive's own comment lines, not the merged tags.
            let value = directive
                .comment
                .lines()
                .flat_map(crate::parse::parse_tags)
                .filter(|(name, _)| name == "type")
                .map(|(_, value)| value)
                .find(|value| {
                    !HLEDGER_TYPE_CODES.contains(&value.trim().to_lowercase().as_str())
                })?;
            Some((directive, value))
        })
        .min_by_key(|(directive, _)| (file_rank(&directive.source_file), directive.position.line))
        .map(|(directive, value)| {
            Problem::at(
                Stage::Parseable,
                &directive.source_file,
                Some(directive.position.line),
                format!(
                    "invalid account type code {value}, should be one of A, L, E, R, X, C, V, G, \
                     U, M, Asset, Liability, Equity, Revenue, Expense, Cash, Conversion, Gain, \
                     UnrealisedGain, Imbalance"
                ),
            )
        })
}

fn autobalanced(journal: &Journal) -> Outcome {
    // In file order, named at the entry's first line, as hledger does.
    match check_transaction_balances(journal) {
        Err(_) => Outcome::Unchecked("an entry's sum is too large to check".to_string()),
        Ok(failures) => Outcome::failing(failures.first().map(|failure| {
            Problem::at(
                Stage::Autobalanced,
                &failure.source_file,
                Some(failure.position.line),
                failure.message(),
            )
        })),
    }
}

fn lots(journal: &Journal) -> Outcome {
    Outcome::failing(
        journal
            .findings
            .iter()
            .find(|finding| finding.kind == FindingKind::Lots)
            .map(|finding| Problem::finding(Stage::Lots, finding)),
    )
}

fn balance_assertions(journal: &Journal) -> Outcome {
    // Time entries count toward an account's balance when an assertion is
    // checked, and Ledgeline checks assertions over the journal's own entries
    // only.
    if let Some(account) = asserted_time_account(journal) {
        return Outcome::Unchecked(format!(
            "time entries post to {account}, which a balance assertion checks, and Ledgeline \
             doesn't check assertions over time entries"
        ));
    }
    // In date order, named at the assertion's line, as hledger does.
    match check_balance_assertions(journal) {
        Err(_) => Outcome::Unchecked("a balance is too large to check".to_string()),
        Ok(failures) => Outcome::failing(failures.first().map(|failure| {
            Problem::at(
                Stage::Assertions,
                &failure.source_file,
                Some(failure.position.line),
                failure.message(),
            )
        })),
    }
}

/// An account a balance assertion checks that a time entry posts to: the
/// account itself, or a subaccount for an inclusive (`=*`) assertion.
fn asserted_time_account(journal: &Journal) -> Option<String> {
    if journal.time_transactions.is_empty() {
        return None;
    }
    let timed: HashSet<&str> = journal
        .time_transactions
        .iter()
        .flat_map(|txn| &txn.postings)
        .map(|posting| posting.account.0.as_str())
        .collect();
    journal
        .transactions
        .iter()
        .flat_map(|txn| &txn.postings)
        .find_map(|posting| {
            let assertion = posting.balance_assertion.as_ref()?;
            let account = posting.account.0.as_str();
            let covered = timed.iter().any(|timed| {
                *timed == account
                    || (assertion.inclusive
                        && timed
                            .strip_prefix(account)
                            .is_some_and(|rest| rest.starts_with(':')))
            });
            covered.then(|| account.to_string())
        })
}

fn assert_directives(journal: &Journal, today: &str) -> Outcome {
    if journal.assert_rules.is_empty() {
        return Outcome::Pass;
    }
    if !journal.time_transactions.is_empty() {
        return Outcome::Unchecked(
            "an assert directive can match time entries, and Ledgeline doesn't check assert \
             directives over them"
                .to_string(),
        );
    }
    // Checked after every balance assertion, in file order; the first that
    // fails is named at its line.
    let checks = check_assert_rules(journal, today);
    if let Some(failed) = checks
        .iter()
        .find(|check| check.outcome == AssertOutcome::Failed)
    {
        let rule = &journal.assert_rules[failed.rule];
        return Outcome::Fail(Problem::at(
            Stage::Assertions,
            &rule.source_file,
            Some(rule.position.line),
            failed.message.clone(),
        ));
    }
    checks
        .into_iter()
        .next()
        .map_or(Outcome::Pass, |unchecked| {
            Outcome::Unchecked(unchecked.message)
        })
}

// ---------------------------------------------------------------------------
// accounts and commodities
// ---------------------------------------------------------------------------

/// Every posting hledger checks, in its order: the journal's entries in the
/// order the parser read them (an include's where the include sits, not in
/// date order), each posting in turn; then the time entries. hledger checks
/// those where their include sits too, which Ledgeline doesn't record, so
/// with problems in both the one named may differ.
fn postings(journal: &Journal) -> impl Iterator<Item = (&Transaction, usize, &Posting)> {
    journal
        .transactions
        .iter()
        .chain(&journal.time_transactions)
        .flat_map(|txn| {
            txn.postings
                .iter()
                .enumerate()
                .map(move |(at, posting)| (txn, at, posting))
        })
}

fn accounts(journal: &Journal, lines: &Lines<'_>) -> Outcome {
    // Only the exact name declares an account: a declared parent doesn't
    // declare its children, nor a child its parent, and case matters. Names
    // are compared after aliases and `apply account`, which rewrite `account`
    // directives in force at them as they rewrite postings; a declaration
    // anywhere counts, before or after the posting.
    let declared: HashSet<&str> = journal
        .accounts
        .iter()
        .map(|declaration| declaration.name.0.as_str())
        .collect();
    Outcome::failing(
        postings(journal)
            // Checked: real, virtual and balanced-virtual postings, a zero one
            // carrying only an assertion, written gain and equity conversion
            // postings, and time entries. Exempt: postings lot tracking
            // generates (its gain postings), and lot subaccounts, which the
            // parser reads as their base account. Not checked at all: accounts
            // only `=` or `~` rules, or `assert` directives, name.
            .find(|(_, _, posting)| {
                posting.generated.is_none() && !declared.contains(posting.account.0.as_str())
            })
            .map(|(txn, at, posting)| {
                Problem::at(
                    Stage::Accounts,
                    &txn.source_file,
                    Some(lines.posting(txn, at)),
                    format!("account \"{}\" has not been declared", posting.account.0),
                )
            }),
    )
}

fn commodities(journal: &Journal, lines: &Lines<'_>) -> Outcome {
    // Only a `commodity` directive declares a commodity, anywhere in the
    // books: `D` doesn't. The no-symbol commodity is one too, declared as
    // `commodity 1000.00` or `commodity ""`. An amount written with a
    // commodity alias is read in the declared commodity, wherever the alias
    // is declared.
    let declared: HashSet<&Commodity> = journal.declared_commodities.iter().collect();
    let undeclared = |commodity: &Commodity| !declared.contains(commodity);
    // Every P directive is checked before any posting, in the order the parser
    // read them (not date order), its commodity before its price's.
    if journal.prices.commodities().iter().any(undeclared) {
        let found = journal.prices.iter().enumerate().find_map(|(at, price)| {
            [price.commodity(), price.target()]
                .into_iter()
                .find(|commodity| undeclared(commodity))
                .map(|commodity| (at, price.source_file(), commodity.clone()))
        });
        if let Some((at, file, commodity)) = found {
            return Outcome::Fail(Problem::at(
                Stage::Commodities,
                file,
                lines.price(journal, file, at),
                undeclared_commodity(&commodity),
            ));
        }
    }
    Outcome::failing(
        postings(journal)
            .find_map(|(txn, at, posting)| {
                // A posting's amounts, then its balance assertion's: inferred
                // amounts and the amounts of generated gain postings count, a
                // cost (`@`, `@@`) or lot basis (`{}`) doesn't, and a bare zero
                // amount has no commodity to check. A bare zero in an
                // assertion is checked, in the no-symbol commodity.
                posting
                    .amounts
                    .iter()
                    .filter(|amount| !bare_zero(amount))
                    .map(|amount| &amount.commodity)
                    .chain(
                        posting
                            .balance_assertion
                            .as_ref()
                            .map(|assertion| &assertion.amount.commodity),
                    )
                    .find(|commodity| undeclared(commodity))
                    .map(|commodity| (txn, at, commodity))
            })
            .map(|(txn, at, commodity)| {
                Problem::at(
                    Stage::Commodities,
                    &txn.source_file,
                    Some(lines.posting(txn, at)),
                    undeclared_commodity(commodity),
                )
            }),
    )
}

/// A zero written without a symbol: `0`, `0.00`.
fn bare_zero(amount: &Amount) -> bool {
    amount.commodity.0.is_empty() && amount.quantity.is_zero()
}

fn undeclared_commodity(commodity: &Commodity) -> String {
    format!("commodity \"{}\" has not been declared", commodity.0)
}

// ---------------------------------------------------------------------------
// Lines
// ---------------------------------------------------------------------------

/// Finds a posting's or a price's own line in its file's text. Every answer
/// is cross-checked by counting: when the lines found don't match the items
/// the journal has from there, no line is named rather than a wrong one.
struct Lines<'a> {
    sources: &'a dyn Sources,
}

impl Lines<'_> {
    /// The line of `txn`'s posting at `at`, else the entry's first line.
    fn posting(&self, txn: &Transaction, at: usize) -> u32 {
        let first = txn.source_span.0.line;
        if txn.postings[at].generated.is_some() {
            // hledger names a generated posting at its entry's last line.
            return txn.source_span.1.line.saturating_sub(1).max(first);
        }
        let nth = txn.postings[..at]
            .iter()
            .filter(|posting| posting.generated.is_none())
            .count();
        self.written_posting(txn, nth).unwrap_or(first)
    }

    /// The line of the `nth` posting `txn`'s file writes: its `nth` indented
    /// line that isn't a comment, below the first.
    fn written_posting(&self, txn: &Transaction, nth: usize) -> Option<u32> {
        let text = self.sources.text(&txn.source_file)?;
        let first = txn.source_span.0.line as usize;
        let end = txn.source_span.1.line as usize;
        let found: Vec<usize> = text
            .lines()
            .enumerate()
            .take(end.saturating_sub(1))
            .skip(first)
            .filter(|(_, line)| crate::edit::is_posting_content(line))
            .map(|(index, _)| index + 1)
            .collect();
        let written = txn
            .postings
            .iter()
            .filter(|posting| posting.generated.is_none())
            .count();
        (found.len() == written)
            .then(|| found.get(nth).and_then(|&line| u32::try_from(line).ok()))
            .flatten()
    }

    /// The line of the price at `at` (in declaration order), which is in
    /// `file`: that file's matching `P` line.
    fn price(&self, journal: &Journal, file: &Path, at: usize) -> Option<u32> {
        let text = self.sources.text(file)?;
        let from_file: Vec<usize> = journal
            .prices
            .iter()
            .enumerate()
            .filter(|(_, price)| price.source_file() == file)
            .map(|(index, _)| index)
            .collect();
        let nth = from_file.iter().position(|&index| index == at)?;
        let found: Vec<usize> = text
            .lines()
            .enumerate()
            .filter(|(_, line)| {
                line.strip_prefix('P')
                    .is_some_and(|rest| rest.starts_with([' ', '\t']))
            })
            .map(|(index, _)| index + 1)
            .collect();
        (found.len() == from_file.len())
            .then(|| found.get(nth).and_then(|&line| u32::try_from(line).ok()))
            .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_journal;
    use std::collections::HashMap;

    const TODAY: &str = "2026-12-19";

    fn journal(text: &str) -> Arc<Journal> {
        Arc::new(parse_journal(text, "main.journal").expect("parses"))
    }

    /// The text of `main.journal`, the one file of a test journal.
    struct Text(HashMap<PathBuf, String>);

    impl Text {
        fn of(journal: &Journal, text: &str) -> Self {
            Self(HashMap::from([(
                journal.source_files[0].clone(),
                text.to_string(),
            )]))
        }
    }

    impl Sources for Text {
        fn text(&self, file: &Path) -> Option<String> {
            self.0.get(file).cloned()
        }
    }

    fn verdicts(text: &str) -> Verdicts {
        let journal = journal(text);
        check_journal(&journal, TODAY, &Text::of(&journal, text))
    }

    /// The failing problem's stage, line and message, or a panic naming what
    /// came back instead.
    fn failure(outcome: &Outcome) -> (Stage, Option<u32>, &str) {
        match outcome {
            Outcome::Fail(problem) => (problem.stage, problem.line, problem.message.as_str()),
            other => panic!("expected a failure, got {other:?}"),
        }
    }

    const DECLARED: &str = "commodity $1000.00\naccount assets:bank\naccount expenses:food\n\n";

    #[test]
    fn commands_run_hledger_s_argument_lists() {
        assert_eq!(Command::Check.args(), ["check"]);
        assert_eq!(Command::Accounts.args(), ["check", "accounts"]);
        assert_eq!(Command::Commodities.args(), ["check", "commodities"]);
        assert_eq!(Stage::Autobalanced.name(), "autobalanced");
    }

    #[test]
    fn an_undecided_check_does_not_hide_a_later_failure() {
        let unchecked = || Outcome::Unchecked("why".to_string());
        let problem = Problem::at(
            Stage::Accounts,
            Path::new("a.journal"),
            Some(3),
            "bad".to_string(),
        );
        let fail = || Outcome::Fail(problem.clone());
        assert_eq!(Outcome::Pass.then(|| Outcome::Pass), Outcome::Pass);
        assert_eq!(Outcome::Pass.then(unchecked), unchecked());
        assert_eq!(unchecked().then(|| Outcome::Pass), unchecked());
        assert_eq!(unchecked().then(fail), fail());
        assert_eq!(fail().then(unchecked), fail());
        assert_eq!(
            problem.to_string(),
            "a.journal:3: bad",
            "a problem reads like hledger's"
        );
    }

    #[test]
    fn a_clean_journal_passes_all_three() {
        let v = verdicts(&format!(
            "{DECLARED}2026-01-01 food\n    assets:bank  $-10 = $-10\n    expenses:food  $10\n"
        ));
        assert_eq!(v.check, Outcome::Pass);
        assert_eq!(v.accounts, Outcome::Pass);
        assert_eq!(v.commodities, Outcome::Pass);
    }

    #[test]
    fn an_undeclared_account_is_named_at_its_posting_line() {
        let text = "commodity $1000.00\naccount assets:bank\n\n2026-01-01 food\n    ; note\n    \
                    assets:bank  $-10\n    expenses:food  $10\n";
        let v = verdicts(text);
        assert_eq!(v.check, Outcome::Pass);
        assert_eq!(v.commodities, Outcome::Pass);
        assert_eq!(
            failure(&v.accounts),
            (
                Stage::Accounts,
                Some(7),
                "account \"expenses:food\" has not been declared"
            )
        );
        // Without the text, the entry's first line.
        let j = journal(text);
        let blind = check_journal(&j, TODAY, &NoSources);
        assert_eq!(failure(&blind.accounts).1, Some(4));
        // Text that disagrees with the journal names no posting line.
        let other = Text::of(&j, "x\n\n\n2026-01-01\n    a\n");
        assert_eq!(
            failure(&check_journal(&j, TODAY, &other).accounts).1,
            Some(4)
        );
    }

    #[test]
    fn exact_names_only_and_declarations_anywhere() {
        // A declared child declares no parent.
        let v = verdicts(
            "commodity $1000.00\naccount assets:bank:checking\naccount expenses:food\n\n\
             2026-01-01\n    assets:bank  $-1\n    expenses:food  $1\n",
        );
        assert_eq!(
            failure(&v.accounts).2,
            "account \"assets:bank\" has not been declared"
        );
        // A declaration after the use counts.
        let v = verdicts(
            "commodity $1000.00\n2026-01-01\n    assets:bank  $-1\n    expenses:food  $1\n\n\
             account assets:bank\naccount expenses:food\n",
        );
        assert_eq!(v.accounts, Outcome::Pass);
    }

    #[test]
    fn rules_and_generated_gains_are_not_checked_for_accounts() {
        let v = verdicts(&format!(
            "{DECLARED}commodity ACME\naccount assets:broker\n\n= expenses:food\n    \
             (budget:food)  *-1\n\n~ monthly\n    expenses:rent  $5\n    assets:bank\n\n\
             2026-01-15 buy\n    assets:broker  10 ACME {{$50}}\n    assets:bank  $-500\n\n\
             2026-03-01 sell\n    assets:broker  -10 ACME {{$50}} @ $70\n    assets:bank  $700\n"
        ));
        assert_eq!(v.check, Outcome::Pass);
        assert_eq!(v.accounts, Outcome::Pass);
    }

    #[test]
    fn a_generated_gain_s_commodity_is_checked_at_the_entry_s_last_line() {
        let text = "commodity EUR\ncommodity ACME\naccount assets:broker\naccount assets:bank\n\
                    account equity\n\n2026-01-15 gift\n    assets:broker  10 ACME {$50}\n    \
                    equity  -10 ACME\n\n2026-03-01 sell\n    assets:broker  -10 ACME {$50} @ 60 \
                    EUR\n    assets:bank  600 EUR\n";
        let v = verdicts(text);
        assert_eq!(v.check, Outcome::Pass, "{v:?}");
        assert_eq!(
            failure(&v.commodities),
            (
                Stage::Commodities,
                Some(13),
                "commodity \"$\" has not been declared"
            )
        );
    }

    #[test]
    fn costs_lot_bases_and_bare_zeros_are_not_checked_but_assertions_are() {
        let v = verdicts(
            "commodity EUR\ncommodity ACME\naccount assets:bank\naccount assets:cash\n\n\
             2026-01-01\n    assets:bank  10 EUR @ $1.10\n    assets:cash  -10 EUR @@ $11\n\n\
             2026-01-02\n    assets:cash  0\n    assets:bank  0.00\n",
        );
        assert_eq!(v.commodities, Outcome::Pass, "{v:?}");
        let text = "commodity $1000.00\naccount assets:bank\naccount assets:cash\n\n\
                    2026-01-01\n    assets:bank  $0 = 0\n    assets:cash  $0\n";
        assert_eq!(
            failure(&verdicts(text).commodities),
            (
                Stage::Commodities,
                Some(6),
                "commodity \"\" has not been declared"
            )
        );
    }

    #[test]
    fn d_styles_bare_numbers_without_declaring_them() {
        let v = verdicts(
            "D $1000.00\naccount assets:bank\naccount assets:cash\n\n2026-01-01\n    \
             assets:bank  10\n    assets:cash  -10\n",
        );
        assert_eq!(
            failure(&v.commodities).2,
            "commodity \"$\" has not been declared"
        );
        let v = verdicts(
            "commodity \"\"\naccount assets:bank\naccount assets:cash\n\n2026-01-01\n    \
             assets:bank  10\n    assets:cash  -10\n",
        );
        assert_eq!(
            v.commodities,
            Outcome::Pass,
            "commodity \"\" declares bare numbers"
        );
    }

    #[test]
    fn prices_are_checked_first_at_their_own_line() {
        let text = "commodity $1000.00\naccount assets:bank\naccount equity\n\n2026-01-01\n    \
                    assets:bank  10 GBP\n    equity  -10 GBP\n\nP 2027-01-01 EUR $1.10\n\
                    P 2025-01-01 CHF $1.10\n";
        let v = verdicts(text);
        assert_eq!(
            failure(&v.commodities),
            (
                Stage::Commodities,
                Some(9),
                "commodity \"EUR\" has not been declared"
            )
        );
        let j = journal(text);
        assert_eq!(
            failure(&check_journal(&j, TODAY, &NoSources).commodities).1,
            None,
            "without the text a price has no line"
        );
    }

    #[test]
    fn unknown_type_codes_fail_parsing_at_the_directive() {
        let body = "\n2026-01-01\n    assets:bank  $10\n    equity\n";
        for (directives, line) in [
            ("account assets:bank\naccount equity  ; type: Q\n", 3),
            ("account assets:bank  ; type: Assets\naccount equity\n", 2),
            ("account assets:bank  ; type: income\naccount equity\n", 2),
            ("account assets:bank  ; type:\naccount equity\n", 2),
            ("account assets:bank\naccount equity\n  ; type: Q\n", 3),
            (
                "account assets:bank  ; type: A\naccount equity\naccount assets:bank  ; type: Q\n",
                4,
            ),
        ] {
            let v = verdicts(&format!("commodity $1000.00\n{directives}{body}"));
            let (stage, at, message) = failure(&v.check);
            assert_eq!((stage, at), (Stage::Parseable, Some(line)), "{directives}");
            assert!(
                message.starts_with("invalid account type code"),
                "{message}"
            );
            assert_eq!(v.accounts, v.check, "every command runs the default checks");
        }
        let v = verdicts(&format!(
            "commodity $1000.00\naccount assets:bank  ; type: ASSET\naccount equity  ; type: \
             e\naccount revenues:gain  ; type: Gains\n{body}"
        ));
        assert_eq!(v.check, Outcome::Pass);
    }

    #[test]
    fn the_default_checks_come_first_in_hledger_s_order() {
        // Unbalanced (later in the file) before a failed assertion.
        let v = verdicts(
            "commodity $1000.00\naccount assets:bank\naccount equity\n\n2026-01-01\n    \
             assets:bank  $10 = $11\n    expenses:x  $-10\n\n2026-01-02\n    assets:bank  $10\n    \
             equity  $-9\n",
        );
        let unbalanced = failure(&v.check);
        assert_eq!((unbalanced.0, unbalanced.1), (Stage::Autobalanced, Some(9)));
        assert_eq!(v.accounts, v.check);
        // An assertion before an assert directive, both before accounts.
        let v = verdicts(
            "commodity $1000.00\naccount assets:bank\naccount equity\n\nassert none  \
             assets:bank\n\n2026-01-01\n    assets:bank  $10 = $11\n    expenses:x  $-10\n",
        );
        assert_eq!(
            (failure(&v.accounts).0, failure(&v.accounts).1),
            (Stage::Assertions, Some(8))
        );
    }

    #[test]
    fn included_csv_data_leaves_every_command_unchecked() {
        let j = journal(
            "commodity $1000.00\naccount assets:bank\ninclude bank.csv\n\n2026-01-01\n    \
             assets:bank  $10\n    expenses:x  $-10\n",
        );
        let v = check_journal(&j, TODAY, &NoSources);
        for command in Command::ALL {
            assert!(
                matches!(v.get(command), Outcome::Unchecked(why) if why.contains("CSV")),
                "{command:?}: {:?}",
                v.get(command)
            );
        }
    }

    #[test]
    fn assertions_beside_time_entries_are_refused() {
        // A Ledgeline journal parsed from text reads no included time file, so
        // the time entry is put in by hand.
        let mut j = (*journal(
            "commodity 1.00\naccount client:beta\naccount assets:bank\n\n2026-01-07\n    \
             (client:beta)  0 = 2\n\n2026-01-08\n    (assets:bank)  1 = 1\n",
        ))
        .clone();
        let mut time = j.transactions[0].clone();
        time.postings[0].balance_assertion = None;
        j.time_transactions.push(time);
        let v = check_journal(&Arc::new(j.clone()), TODAY, &NoSources);
        assert!(
            matches!(&v.check, Outcome::Unchecked(why) if why.contains("client:beta")),
            "{v:?}"
        );
        // An inclusive assertion on the parent covers it too; another account doesn't.
        j.transactions[0].postings[0].account.0 = "client".to_string();
        let inclusive = |j: &mut Journal, inclusive: bool| {
            if let Some(assertion) = j.transactions[0].postings[0].balance_assertion.as_mut() {
                assertion.inclusive = inclusive;
            }
        };
        inclusive(&mut j, true);
        assert_eq!(asserted_time_account(&j).as_deref(), Some("client"));
        inclusive(&mut j, false);
        assert_eq!(asserted_time_account(&j), None);
        // An assert directive beside time entries is refused.
        let mut ruled = (*journal("assert none  assets:closed\n")).clone();
        ruled.time_transactions = j.time_transactions.clone();
        assert!(matches!(
            assert_directives(&ruled, TODAY),
            Outcome::Unchecked(_)
        ));
    }

    #[test]
    fn an_assert_directive_ledgeline_cannot_evaluate_is_unchecked() {
        let v = verdicts(&format!(
            "{DECLARED}assert none  expr:'a OR b'\n\n2026-01-01\n    assets:bank  $-1\n    \
             expenses:food  $1\n"
        ));
        assert!(matches!(v.check, Outcome::Unchecked(_)), "{v:?}");
        // A certain failure after it still fails.
        let v = verdicts(&format!(
            "{DECLARED}assert none  expr:'a OR b'\n\n2026-01-01\n    assets:bank  $-1\n    \
             expenses:other  $1\n"
        ));
        assert_eq!(failure(&v.accounts).0, Stage::Accounts);
    }
}
