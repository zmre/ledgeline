//! Which engine turns a statement into transactions, and the native engine's
//! side of an import.
//!
//! Imports run on Ledgeline's own CSV rules engine ([`crate::rules::exec`])
//! wherever it supports the rules file. It reads the CSV the way hledger's
//! CSV reader does, and the import oracle checks it against hledger. What it
//! doesn't run (a construct it can't reproduce exactly, marked
//! [`ExecError::unsupported`]) goes to hledger on a desktop that has one;
//! everywhere else the engine's own message is the answer. A hidden
//! preference ([`ENGINE_PREF`] = `"hledger"`) sends every import to hledger,
//! for comparing the two by hand.
//!
//! The native side of each step lives here: reading the data
//! ([`convert`]), `--alias` rewriting ([`CliAliases`]), writing the proposal
//! ([`render_entries`]) and the balance a statement is reconciled against
//! ([`account_balance`]). The pipeline ([`super::pipeline`]) decides which
//! engine a plan uses and calls one or the other.

use std::path::Path;
use std::sync::Arc;

use crate::decimal::Dec;
use crate::model::{Amount, Commodity, DigitGroups, Journal, Transaction};
use crate::rules::exec::{self, Conversion, ExecError, program::ReadFile, regex::HRegex};

/// The global UI preference that picks the import engine. Hidden: nothing in
/// Settings shows it. `"hledger"` sends every import to hledger; anything
/// else (or nothing) is the default, the native engine.
pub const ENGINE_PREF: &str = "engine";

/// The UI preference for how an imported entry balanced by two commodities
/// is written: `true` (the default) writes the conversion cost hledger
/// infers explicitly (`@@` or `@`), `false` leaves it implicit as the
/// statement gives it.
pub const EXPLICIT_COSTS_PREF: &str = "importExplicitCosts";

/// Which engine an import should prefer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EnginePreference {
    /// The native engine, falling back to hledger only for what it doesn't
    /// run.
    #[default]
    Native,
    /// hledger for everything (the hidden override).
    Hledger,
}

impl EnginePreference {
    /// The preference [`ENGINE_PREF`] holds.
    #[must_use]
    pub fn from_pref(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some(value) if value.eq_ignore_ascii_case("hledger") => Self::Hledger,
            _ => Self::Native,
        }
    }
}

/// How an imported entry balanced by two commodities is written
/// ([`EXPLICIT_COSTS_PREF`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImpliedCosts {
    /// Write the inferred conversion cost on the entry (`@@`), so the
    /// journal says what hledger would infer.
    #[default]
    Explicit,
    /// Leave the conversion implicit, as the rules produced it.
    Implicit,
}

impl ImpliedCosts {
    /// The setting [`EXPLICIT_COSTS_PREF`] holds.
    #[must_use]
    pub fn from_pref(explicit: Option<bool>) -> Self {
        if explicit == Some(false) {
            Self::Implicit
        } else {
            Self::Explicit
        }
    }
}

/// One data file for the native engine to read.
pub struct NativeInput<'a> {
    /// The data file's name: its extension picks the default separator, and
    /// messages and source positions name it.
    pub data: &'a Path,
    /// The data itself.
    pub bytes: &'a [u8],
    /// The rules file, read through the caller's `read` along with
    /// everything it includes.
    pub rules: &'a Path,
    /// Whether the data is Ledgeline's own converted CSV (comma separated,
    /// UTF-8) rather than the file a bank wrote. A rules file's `separator`
    /// and `encoding` describe the bank's file, so they are set aside for
    /// the converted one.
    pub converted: bool,
}

/// Read a rules file from disk: the `read` a desktop caller gives
/// [`convert`].
///
/// # Errors
/// The file can't be read.
pub fn read_from_disk(path: &Path) -> std::io::Result<String> {
    std::fs::read_to_string(path)
}

/// Run the rules over the data.
///
/// # Errors
/// The engine's [`ExecError`]: the rules file and line, and the CSV record
/// once the data is being read.
pub fn convert(input: &NativeInput<'_>, read: &mut ReadFile<'_>) -> Result<Conversion, ExecError> {
    let mut program = exec::program::load(input.rules, read)?;
    if input.converted {
        program.settings.separator = Some(',');
        program.settings.encoding = None;
    }
    exec::convert_with(&program, input.data, input.bytes)
}

/// [`convert`], then `aliases` over every posting: what
/// `hledger --alias=… print -f DATA --rules RULES` prints, as transactions.
/// Candidate scoring and the rule previews read this.
///
/// # Errors
/// As [`convert`] and [`CliAliases::parse`].
pub fn print(
    input: &NativeInput<'_>,
    read: &mut ReadFile<'_>,
    aliases: &[String],
) -> Result<Journal, ExecError> {
    let aliases = CliAliases::parse(aliases)?;
    let mut journal = convert(input, read)?.journal;
    aliases.apply_to(&mut journal)?;
    Ok(journal)
}

/// Which engine reads a rules file for a caller with its own hledger code: a
/// preview, a check, a score. See [`choose_print`].
#[derive(Debug)]
pub enum Printed<H> {
    /// The native engine read it, aliases applied.
    Native(Box<Journal>),
    /// Run it on this hledger instead: the user asked for hledger, or the
    /// engine refused a construct it doesn't run and hledger is here.
    Hledger(H),
    /// The engine's error, for the caller to show.
    Failed(ExecError),
}

/// [`print`] on the native engine, or the caller's hledger when `prefer`
/// asks for it or the engine refused something it doesn't run.
/// `hledger` is only called when one of those happens. A preference for
/// hledger with none usable reads natively rather than failing.
pub fn choose_print<H>(
    prefer: EnginePreference,
    input: &NativeInput<'_>,
    read: &mut ReadFile<'_>,
    aliases: &[String],
    hledger: impl FnOnce() -> Option<H>,
) -> Printed<H> {
    let mut hledger = Some(hledger);
    let mut resolve = || hledger.take().and_then(|resolve| resolve());
    if prefer == EnginePreference::Hledger
        && let Some(found) = resolve()
    {
        return Printed::Hledger(found);
    }
    match print(input, read, aliases) {
        Ok(journal) => Printed::Native(Box::new(journal)),
        Err(error) if error.unsupported => match resolve() {
            Some(found) => Printed::Hledger(found),
            None => Printed::Failed(error),
        },
        Err(error) => Printed::Failed(error),
    }
}

/// A journal the native engine printed, as journal text: what
/// `hledger print` would answer, in core's writer's syntax.
#[must_use]
pub fn print_text(journal: &Journal) -> String {
    render_entries(
        &journal.transactions,
        &WriteStyle::of(journal),
        ImpliedCosts::Explicit,
    )
}

// ---------------------------------------------------------------------------
// --alias
// ---------------------------------------------------------------------------

/// `--alias` arguments, ready to rewrite account names as hledger does.
///
/// Verified against hledger: options apply left to right, each to the result
/// of the ones before it. `OLD=NEW` matches the whole account name or a
/// prefix ending at `:`, case-sensitively; `/REGEX/=REPL` is case-insensitive
/// and replaces every match, with `\1` for a match group. Whitespace around
/// the `=` is dropped.
pub struct CliAliases(Vec<CliAlias>);

enum CliAlias {
    Plain { old: String, new: String },
    Regex { regex: HRegex, replacement: String },
}

impl CliAliases {
    /// Parse `--alias` values (`OLD=NEW` or `/REGEX/=REPL`).
    ///
    /// # Errors
    /// An [`ExecError`] for a value that isn't an alias, or (marked
    /// unsupported) a regular expression this engine doesn't run.
    pub fn parse(arguments: &[String]) -> Result<Self, ExecError> {
        arguments
            .iter()
            .map(|argument| parse_alias(argument))
            .collect::<Result<Vec<_>, _>>()
            .map(Self)
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `account`, rewritten.
    ///
    /// # Errors
    /// A regular expression too complex to match (marked unsupported).
    pub fn apply(&self, account: &str) -> Result<String, ExecError> {
        let mut name = account.to_string();
        for alias in &self.0 {
            name = match alias {
                CliAlias::Plain { old, new } => {
                    if name == *old {
                        new.clone()
                    } else if let Some(rest) = name.strip_prefix(old.as_str())
                        && rest.starts_with(':')
                    {
                        format!("{new}{rest}")
                    } else {
                        name
                    }
                }
                CliAlias::Regex { regex, replacement } => regex
                    .replace_all(&name, replacement)
                    .map_err(|error| ExecError::plain(error.to_string()).unsupported())?,
            };
        }
        Ok(name)
    }

    /// Every posting account of `journal`, rewritten.
    ///
    /// # Errors
    /// As [`Self::apply`].
    pub fn apply_to(&self, journal: &mut Journal) -> Result<(), ExecError> {
        if self.is_empty() {
            return Ok(());
        }
        for txn in &mut journal.transactions {
            for posting in &mut txn.postings {
                posting.account.0 = self.apply(&posting.account.0)?;
                posting.account_as_written = None;
            }
        }
        Ok(())
    }
}

fn parse_alias(argument: &str) -> Result<CliAlias, ExecError> {
    let bad = || ExecError::plain(format!("`{argument}` is not an account alias (OLD=NEW)"));
    if let Some(body) = argument.trim_start().strip_prefix('/') {
        // The pattern ends at the first `/` not escaped by a backslash.
        let mut escaped = false;
        let end = body
            .char_indices()
            .find(|(_, c)| {
                let closes = *c == '/' && !escaped;
                escaped = *c == '\\' && !escaped;
                closes
            })
            .map(|(at, _)| at)
            .ok_or_else(bad)?;
        let pattern = &body[..end];
        let replacement = body[end + 1..]
            .trim_start()
            .strip_prefix('=')
            .ok_or_else(bad)?
            .trim();
        let regex = HRegex::compile(pattern)
            .map_err(|error| ExecError::plain(format!("account alias: {error}")).unsupported())?;
        return Ok(CliAlias::Regex {
            regex,
            replacement: replacement.to_string(),
        });
    }
    let (old, new) = argument.split_once('=').ok_or_else(bad)?;
    Ok(CliAlias::Plain {
        old: old.trim().to_string(),
        new: new.trim().to_string(),
    })
}

// ---------------------------------------------------------------------------
// Writing the proposal
// ---------------------------------------------------------------------------

/// The number style a proposal is written in, so the target journal reads
/// every amount back as the same number, grouped as the journal groups it,
/// as `hledger import` writes it (verified on hledger 2.0.99):
///
/// - A commodity a `commodity` directive declares: its decimal mark and
///   digit groups.
/// - Any other: the decimal mark and digit groups of the first amount in the
///   journal written with digit groups (`$1.000,00`), as hledger infers the
///   commodity's style; none such, no groups.
/// - The decimal mark, failing both: the journal's own `decimal-mark`, else
///   `.`.
///
/// Each amount keeps the places the statement gave it, as `hledger import`
/// does. A whole number with a group mark ends in its decimal mark
/// (`$1,234.`), as hledger writes it ([`crate::edit::format_transaction_grouped`]).
#[derive(Debug, Clone, Default)]
pub struct WriteStyle {
    journal_mark: Option<char>,
    styles: Vec<(Commodity, NumberStyle)>,
}

/// One commodity's decimal mark and digit groups, as [`WriteStyle`] writes
/// them.
#[derive(Debug, Clone, Default)]
struct NumberStyle {
    decimal_mark: Option<char>,
    digit_groups: Option<Arc<DigitGroups>>,
}

impl WriteStyle {
    /// The style for writing into `journal`'s files: the journal as parsed,
    /// before automatic postings or inferred costs.
    #[must_use]
    pub fn of(journal: &Journal) -> Self {
        let mut styles: Vec<(Commodity, NumberStyle)> = journal
            .commodity_styles
            .iter()
            .map(|(commodity, style)| {
                (
                    commodity.clone(),
                    NumberStyle {
                        decimal_mark: style.decimal_mark,
                        digit_groups: style.digit_groups.clone(),
                    },
                )
            })
            .collect();
        let written = journal
            .transactions
            .iter()
            .flat_map(|txn| &txn.postings)
            .filter(|posting| !posting.elided && posting.generated.is_none())
            .flat_map(|posting| &posting.amounts);
        for amount in written {
            let Some(groups) = &amount.style.digit_groups else {
                continue;
            };
            if styles.iter().any(|(seen, _)| *seen == amount.commodity) {
                continue;
            }
            styles.push((
                amount.commodity.clone(),
                NumberStyle {
                    decimal_mark: amount.style.decimal_mark,
                    digit_groups: Some(Arc::clone(groups)),
                },
            ));
        }
        Self {
            journal_mark: journal.decimal_mark,
            styles,
        }
    }

    fn restyle_one(&self, amount: &mut Amount) {
        let style = self
            .styles
            .iter()
            .find(|(commodity, _)| *commodity == amount.commodity)
            .map(|(_, style)| style);
        let mark = style
            .and_then(|style| style.decimal_mark)
            .or(self.journal_mark)
            .unwrap_or('.');
        amount.style.decimal_mark = Some(mark);
        // A group mark that is also the decimal mark could not be read back.
        amount.style.digit_groups = style
            .and_then(|style| style.digit_groups.clone())
            .filter(|groups| groups.mark != mark);
        amount.commodity_as_written = None;
    }

    fn restyle(&self, amount: &mut Amount) {
        self.restyle_one(amount);
        if let Some(cost) = &mut amount.cost {
            self.restyle_one(&mut cost.amount);
        }
    }
}

/// The proposal for `txns` as journal text, the way a dry run shows it and a
/// commit appends it: each entry followed by a blank line, written by core's
/// journal writer in minimal syntax (a posting the rules left without an
/// amount stays without one).
#[must_use]
pub fn render_entries(txns: &[Transaction], style: &WriteStyle, costs: ImpliedCosts) -> String {
    let mut out = String::new();
    for txn in txns {
        out.push_str(&crate::edit::format_transaction_grouped(&written(
            txn, style, costs,
        )));
        out.push('\n');
    }
    out
}

/// `txn` as it is written into the journal.
fn written(txn: &Transaction, style: &WriteStyle, costs: ImpliedCosts) -> Transaction {
    let mut txn = txn.clone();
    for posting in &mut txn.postings {
        // An amount the journal parser filled in to balance the entry stays
        // blank, unless an assertion rides on the line: a blank amount with
        // `= X` would be a balance assignment, reckoned against the journal
        // rather than the statement.
        if posting.elided && posting.balance_assertion.is_none() {
            posting.amounts.clear();
        }
        posting.account_as_written = None;
    }
    // After the blanking: an entry with a blank leg infers no cost (hledger
    // fills the leg instead), so it is written as it is.
    let mut txn = write_inferred_costs(txn, costs);
    for posting in &mut txn.postings {
        for amount in &mut posting.amounts {
            style.restyle(amount);
        }
        if let Some(assertion) = &mut posting.balance_assertion {
            style.restyle(&mut assertion.amount);
        }
    }
    txn
}

/// An entry balanced by two commodities (`-90 EUR`, `$100`) with the
/// conversion cost hledger infers for it written out (`-90 EUR @@ $100`, on
/// the posting and with the amount hledger infers;
/// [`crate::implied_costs::make_costs_explicit`]), so hledger and Ledgeline
/// read the appended entry the same way with or without inference. With
/// [`ImpliedCosts::Implicit`], the entry as the statement gives it.
fn write_inferred_costs(txn: Transaction, costs: ImpliedCosts) -> Transaction {
    match costs {
        ImpliedCosts::Explicit => crate::implied_costs::make_costs_explicit(&txn),
        ImpliedCosts::Implicit => txn,
    }
}

// ---------------------------------------------------------------------------
// The balance a statement is reconciled against
// ---------------------------------------------------------------------------

/// What `hledger balance ACCOUNT --flat --no-total` reports on its last row
/// for `journal`: the accounts the query `account` matches (a
/// case-insensitive regular expression, as hledger reads a query term),
/// each with its own balance, zero balances hidden, in name order; the last
/// one's balance. `None` when no account has a balance, which the caller
/// reads as zero.
#[must_use]
pub fn account_balance(journal: &Journal, account: &str) -> Option<String> {
    let query = crate::query::Query::from_terms(&[account]);
    if query.unsupported().is_some() {
        return None;
    }
    let mut totals: std::collections::BTreeMap<&str, Vec<Amount>> =
        std::collections::BTreeMap::new();
    for (_, posting) in query.matching_postings(journal) {
        let total = totals.entry(posting.account.0.as_str()).or_default();
        for amount in &posting.amounts {
            match total.iter_mut().find(|t| t.commodity == amount.commodity) {
                Some(sum) => {
                    sum.quantity = sum.quantity.add(amount.quantity).ok()?;
                }
                None => total.push(Amount {
                    cost: None,
                    lot: None,
                    ..amount.clone()
                }),
            }
        }
    }
    let (_, amounts) = totals
        .into_iter()
        .map(|(name, mut amounts)| {
            amounts.retain(|amount| !amount.quantity.is_zero());
            amounts.sort_by(|a, b| a.commodity.0.cmp(&b.commodity.0));
            (name, amounts)
        })
        .rfind(|(_, amounts)| !amounts.is_empty())?;
    Some(
        amounts
            .iter()
            .map(|amount| {
                let mut shown = amount.clone();
                shown.style.digit_groups = None;
                shown.quantity = shown
                    .quantity
                    .max_places(display_precision(journal, &amount.commodity));
                crate::edit::render_amount(&shown)
            })
            .collect::<Vec<_>>()
            .join(", "),
    )
}

/// The places hledger shows `commodity` with: a `commodity` directive's, else
/// the most any amount in the journal was written with.
fn display_precision(journal: &Journal, commodity: &Commodity) -> u32 {
    if let Some((_, style)) = journal
        .commodity_styles
        .iter()
        .find(|(c, _)| c == commodity)
    {
        return style.precision;
    }
    journal
        .transactions
        .iter()
        .flat_map(|txn| &txn.postings)
        .flat_map(|posting| &posting.amounts)
        .filter(|amount| amount.commodity == *commodity)
        .map(|amount| amount.style.precision)
        .max()
        .unwrap_or(0)
}

/// A quantity padded to at least `places` decimals, never rounded.
trait MaxPlaces {
    fn max_places(self, places: u32) -> Self;
}

impl MaxPlaces for Dec {
    fn max_places(self, places: u32) -> Self {
        if self.places < places {
            self.rounded(places).unwrap_or(self)
        } else {
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aliases(args: &[&str]) -> CliAliases {
        CliAliases::parse(&args.iter().map(ToString::to_string).collect::<Vec<_>>())
            .expect("aliases parse")
    }

    #[test]
    fn aliases_apply_as_hledger_was_seen_to() {
        // Left to right, each seeing the previous result.
        assert_eq!(aliases(&["a=x", "x=y"]).apply("a:b:a").unwrap(), "y:b:a");
        assert_eq!(aliases(&["x=y", "a=x"]).apply("a:b:a").unwrap(), "x:b:a");
        // A plain alias: the whole name or a prefix ending at `:`, case
        // sensitive, spaces around `=` dropped.
        assert_eq!(aliases(&["a:b=r"]).apply("a:b:a").unwrap(), "r:a");
        assert_eq!(aliases(&["a =q"]).apply("a:b:a").unwrap(), "q:b:a");
        assert_eq!(aliases(&["A=Q"]).apply("a:b:a").unwrap(), "a:b:a");
        assert_eq!(aliases(&["a=q"]).apply("abc").unwrap(), "abc");
        // A regex alias: case-insensitive, every match, match groups.
        assert_eq!(aliases(&["/a/=Z"]).apply("a:b:a").unwrap(), "Z:b:Z");
        assert_eq!(aliases(&["/A/=Q"]).apply("a:b:a").unwrap(), "Q:b:Q");
        assert_eq!(
            aliases(&["/^(a):(b)/=\\2:\\1"]).apply("a:b:a").unwrap(),
            "b:a:a"
        );
        assert_eq!(aliases(&["/b$/=E"]).apply("a:b").unwrap(), "a:E");
        assert_eq!(aliases(&["/(x)?b/=[\\1]"]).apply("a:b").unwrap(), "a:[]");
    }

    #[test]
    fn an_alias_regex_the_engine_does_not_run_is_unsupported() {
        let error = CliAliases::parse(&["/(?i)x/=y".to_string()])
            .err()
            .expect("refused");
        assert!(error.unsupported, "{error}");
        let error = CliAliases::parse(&["no-equals".to_string()])
            .err()
            .expect("refused");
        assert!(!error.unsupported, "{error}");
    }

    #[test]
    fn the_preferences_read_their_defaults() {
        assert_eq!(EnginePreference::from_pref(None), EnginePreference::Native);
        assert_eq!(
            EnginePreference::from_pref(Some(" HLedger ")),
            EnginePreference::Hledger
        );
        assert_eq!(
            EnginePreference::from_pref(Some("native")),
            EnginePreference::Native
        );
        assert_eq!(ImpliedCosts::from_pref(None), ImpliedCosts::Explicit);
        assert_eq!(ImpliedCosts::from_pref(Some(false)), ImpliedCosts::Implicit);
    }

    #[test]
    fn a_proposal_is_written_in_the_journals_decimal_mark() {
        let conversion = exec::convert(
            Path::new("data.csv"),
            b"2026-01-02,Coffee,\"-3,50\"\n",
            Path::new("data.csv.rules"),
            &mut |_: &Path| {
                Ok(
                    "fields date, description, amount\ndecimal-mark ,\ncurrency $\n\
                    account1 assets:bank\n"
                        .to_string(),
                )
            },
        )
        .expect("converts");
        let plain = render_entries(
            &conversion.journal.transactions,
            &WriteStyle::default(),
            ImpliedCosts::Explicit,
        );
        assert!(plain.contains("$-3.50"), "{plain}");
        assert!(plain.ends_with("\n\n"), "{plain:?}");
        let euro = crate::parse_journal("decimal-mark ,\n", "j").expect("parses");
        let comma = render_entries(
            &conversion.journal.transactions,
            &WriteStyle::of(&euro),
            ImpliedCosts::Explicit,
        );
        assert!(comma.contains("$-3,50"), "{comma}");
    }

    /// The statement `rows` (`date,description,amount`, in `$`) written for
    /// a journal that reads `target`.
    fn proposal_for(target: &str, rows: &str) -> String {
        let conversion = exec::convert(
            Path::new("data.csv"),
            rows.as_bytes(),
            Path::new("data.csv.rules"),
            &mut |_: &Path| {
                Ok(
                    "fields date, description, amount\ncurrency $\naccount1 assets:bank\n"
                        .to_string(),
                )
            },
        )
        .expect("converts");
        let journal = crate::parse_journal(target, "j").expect("parses");
        render_entries(
            &conversion.journal.transactions,
            &WriteStyle::of(&journal),
            ImpliedCosts::Explicit,
        )
    }

    /// The amounts of every `assets:bank` line, as written.
    fn bank_amounts(text: &str) -> Vec<&str> {
        text.lines()
            .filter_map(|line| line.trim().strip_prefix("assets:bank"))
            .map(str::trim)
            .collect()
    }

    /// `text` appended to `target` reads back as the statement's numbers.
    fn reads_back(target: &str, text: &str, expected: &[Dec]) {
        let journal = crate::parse_journal(&format!("{target}\n{text}"), "j").expect("parses");
        let read: Vec<Dec> = journal
            .transactions
            .iter()
            .flat_map(|txn| &txn.postings)
            .filter(|posting| posting.account.0 == "assets:bank")
            .map(|posting| posting.amounts[0].quantity.normalized())
            .collect();
        let expected: Vec<Dec> = expected.iter().map(|q| q.normalized()).collect();
        assert_eq!(read, expected, "{text}");
    }

    const ROWS: &str = "2026-01-02,Pay,4200.5\n2026-01-03,Big,-1234567.891\n\
                        2026-01-04,Round,-1234\n2026-01-05,Coffee,-3\n";

    fn row_quantities() -> [Dec; 4] {
        [
            Dec::new(42005, 1),
            Dec::new(-1_234_567_891, 3),
            Dec::new(-1234, 0),
            Dec::new(-3, 0),
        ]
    }

    #[test]
    fn a_proposal_groups_digits_as_the_declared_commodity_does() {
        // Each amount keeps the statement's places; a whole number with a
        // group mark ends in its decimal mark, all as `hledger import`
        // writes them (seen on hledger 2.0.99).
        for (target, expected) in [
            (
                "commodity $1,000.00\n",
                ["$4,200.5", "$-1,234,567.891", "$-1,234.", "$-3"],
            ),
            (
                "commodity $1.000,00\n",
                ["$4.200,5", "$-1.234.567,891", "$-1.234,", "$-3"],
            ),
            (
                "commodity $1 000,00\n",
                ["$4 200,5", "$-1 234 567,891", "$-1 234,", "$-3"],
            ),
            (
                "commodity $1 000.00\n",
                ["$4 200.5", "$-1 234 567.891", "$-1 234.", "$-3"],
            ),
            (
                "commodity $1,00,000.00\n",
                ["$4,200.5", "$-12,34,567.891", "$-1,234.", "$-3"],
            ),
            // A decimal comma and no groups.
            (
                "commodity $1000,00\n",
                ["$4200,5", "$-1234567,891", "$-1234", "$-3"],
            ),
            // No groups declared.
            (
                "commodity $1000.00\n",
                ["$4200.5", "$-1234567.891", "$-1234", "$-3"],
            ),
        ] {
            let text = proposal_for(target, ROWS);
            assert_eq!(bank_amounts(&text), expected, "{target}");
            reads_back(target, &text, &row_quantities());
        }
    }

    #[test]
    fn a_proposal_groups_an_undeclared_commodity_as_the_journal_first_did() {
        // hledger takes an undeclared commodity's groups (and the decimal
        // mark beside them) from the first amount written with groups.
        for (target, expected) in [
            (
                "2025-01-01 x\n    a  $1000.00\n    b\n\n2025-01-02 y\n    a  $2,000.00\n    b\n",
                ["$4,200.5", "$-1,234,567.891", "$-1,234.", "$-3"],
            ),
            (
                "2025-01-01 x\n    a  $1.000,00\n    b\n",
                ["$4.200,5", "$-1.234.567,891", "$-1.234,", "$-3"],
            ),
            (
                "decimal-mark ,\n2025-01-01 x\n    a  $1.000,00\n    b\n",
                ["$4.200,5", "$-1.234.567,891", "$-1.234,", "$-3"],
            ),
            // Never written with groups: none.
            (
                "2025-01-01 x\n    a  $10\n    b\n",
                ["$4200.5", "$-1234567.891", "$-1234", "$-3"],
            ),
            // Another commodity's groups say nothing about `$`.
            (
                "2025-01-01 x\n    a  1,000.00 EUR\n    b\n",
                ["$4200.5", "$-1234567.891", "$-1234", "$-3"],
            ),
        ] {
            let text = proposal_for(target, ROWS);
            assert_eq!(bank_amounts(&text), expected, "{target}");
            reads_back(target, &text, &row_quantities());
        }
    }

    #[test]
    fn a_whole_entry_is_written_in_the_journals_style() {
        let text = proposal_for("commodity $1,000.00\n", "2026-01-02,Pay,4200.5\n");
        assert_eq!(
            text,
            "2026-01-02 Pay\n    assets:bank     $4,200.5\n    income:unknown  $-4,200.5\n\n"
        );
    }

    fn two_commodities(rows: &str, costs: ImpliedCosts) -> String {
        let conversion = exec::convert(
            Path::new("fx.csv"),
            rows.as_bytes(),
            Path::new("fx.csv.rules"),
            &mut |_: &Path| {
                Ok("fields date, description, usd, eur\n\
                    account1 assets:usd\namount1 %usd\ncurrency1 $\n\
                    account2 assets:eur\namount2 %eur\ncurrency2 EUR\n"
                    .to_string())
            },
        )
        .expect("converts");
        let journal = crate::parse_journal("commodity $1,000.00\ncommodity 1.000,00 EUR\n", "j")
            .expect("parses");
        render_entries(
            &conversion.journal.transactions,
            &WriteStyle::of(&journal),
            costs,
        )
    }

    #[test]
    fn a_conversion_is_written_with_its_cost_unless_the_setting_is_off() {
        let rows = "2026-02-01,Exchange,-1000.00,925.50\n2026-02-02,Again,-2500,2300\n";
        assert_eq!(
            two_commodities(rows, ImpliedCosts::Explicit),
            "2026-02-01 Exchange\n    assets:usd  $-1,000.00 @@ EUR925,50\n    \
             assets:eur  EUR925,50\n\n\
             2026-02-02 Again\n    assets:usd  $-2,500. @@ EUR2.300,\n    \
             assets:eur  EUR2.300,\n\n"
        );
        assert_eq!(
            two_commodities(rows, ImpliedCosts::Implicit),
            "2026-02-01 Exchange\n    assets:usd  $-1,000.00\n    assets:eur  EUR925,50\n\n\
             2026-02-02 Again\n    assets:usd  $-2,500.\n    assets:eur  EUR2.300,\n\n"
        );
    }

    #[test]
    fn a_conversion_with_a_blank_leg_gets_no_cost() {
        // hledger fills the blank leg with a mixed amount and infers nothing.
        let rows = "2026-02-01,Exchange,-1000.00,925.50\n";
        let conversion = exec::convert(
            Path::new("fx.csv"),
            rows.as_bytes(),
            Path::new("fx.csv.rules"),
            &mut |_: &Path| {
                Ok("fields date, description, usd, eur\n\
                    account1 assets:usd\namount1 %usd\ncurrency1 $\n\
                    account2 assets:eur\namount2 %eur\ncurrency2 EUR\n\
                    account3 equity:fx\n"
                    .to_string())
            },
        )
        .expect("converts");
        let text = render_entries(
            &conversion.journal.transactions,
            &WriteStyle::default(),
            ImpliedCosts::Explicit,
        );
        assert!(!text.contains('@'), "{text}");
    }

    #[test]
    fn the_balance_is_hledgers_last_flat_row() {
        let journal = crate::parse_journal(
            "2026-01-01 a\n    assets:bank:checking  $10.00\n    equity\n\n\
             2026-01-02 b\n    assets:bank:checking:sub  $1\n    assets:bank:other  $-1\n",
            "j",
        )
        .expect("parses");
        assert_eq!(
            account_balance(&journal, "assets:bank:checking").as_deref(),
            Some("$1.00")
        );
        assert_eq!(account_balance(&journal, "nothing"), None);
    }
}
