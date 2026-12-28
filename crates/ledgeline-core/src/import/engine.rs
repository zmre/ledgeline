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
use crate::model::{
    Amount, AmountStyle, Commodity, CommoditySide, DigitGroups, Journal, Transaction,
};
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
/// `hledger --alias=… print -f DATA --rules RULES` prints, as transactions
/// (with `--ignore-lots` on hledger 2, as imports run it).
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

/// The style a proposal is written in: each amount's symbol side and
/// spacing, decimal mark and digit groups, as `hledger import` writes them
/// (verified on hledger 2.0.99), so the journal reads every amount back as
/// the same number in the style it already uses:
///
/// - A commodity a `commodity` (or `D`) directive declares: that style.
/// - Any other the journal uses: the style hledger infers from its amounts,
///   taken in hledger's order — `P` directive prices, then every posting
///   amount, then every cost (`@`/`@@`) amount; balance assertions don't
///   count. The symbol's side and spacing come from the first, the digit
///   groups from the first written with groups; the decimal mark is the one
///   those groups imply (`,` beside `.` groups, else `.`), or with no groups
///   the first mark written.
/// - A commodity only the statement uses: the style inferred the same way
///   from the statement's own amounts.
///
/// The one departure from hledger: the decimal mark hledger will READ an
/// appended number with beats the mark it would write, where they differ —
/// hledger itself writes `$-3.50` under `decimal-mark ,` and reads it back
/// as 350. A `decimal-mark` directive in force at the end of the journal is
/// that mark for every commodity; failing one, a `D` directive's mark is for
/// every commodity no `commodity` directive declares (hledger parses those
/// amounts in the `D` style). Failing everything, `.`.
///
/// Each amount keeps the places the statement gave it, as `hledger import`
/// does. A whole number with a group mark ends in its decimal mark
/// (`$1,234.`), as hledger writes it ([`crate::edit::format_transaction_grouped`]).
#[derive(Debug, Clone, Default)]
pub struct WriteStyle {
    /// The `decimal-mark` directive in force at the end of the journal.
    journal_mark: Option<char>,
    /// The decimal mark of the `D` directive in force there.
    default_mark: Option<char>,
    styles: Vec<(Commodity, NumberStyle)>,
}

/// One commodity's style, as [`WriteStyle`] writes it.
#[derive(Debug, Clone)]
struct NumberStyle {
    /// Declared by a `commodity` or `D` directive rather than inferred.
    declared: bool,
    side: CommoditySide,
    spaced: bool,
    decimal_mark: Option<char>,
    digit_groups: Option<Arc<DigitGroups>>,
}

impl NumberStyle {
    fn of(style: &AmountStyle, declared: bool) -> Self {
        Self {
            declared,
            side: style.side,
            spaced: style.spaced,
            decimal_mark: style.decimal_mark,
            digit_groups: style.digit_groups.clone(),
        }
    }
}

/// The style hledger infers for each commodity from `amounts`, in the order
/// it reads them (its `canonicalStyleFrom`), in first-seen order.
fn inferred_styles<'a>(
    amounts: impl IntoIterator<Item = (&'a Commodity, &'a AmountStyle)>,
) -> Vec<(Commodity, NumberStyle)> {
    let mut styles: Vec<(Commodity, NumberStyle)> = Vec::new();
    for (commodity, style) in amounts {
        match styles.iter_mut().find(|(seen, _)| seen == commodity) {
            Some((_, first)) => {
                if first.digit_groups.is_none() {
                    first.digit_groups.clone_from(&style.digit_groups);
                }
                if first.decimal_mark.is_none() {
                    first.decimal_mark = style.decimal_mark;
                }
            }
            None => styles.push((commodity.clone(), NumberStyle::of(style, false))),
        }
    }
    for (_, style) in &mut styles {
        if let Some(groups) = &style.digit_groups {
            style.decimal_mark = Some(if groups.mark == '.' { ',' } else { '.' });
        }
    }
    styles
}

/// The amounts of `txns` that tell hledger a commodity's style, in its
/// order: every amount the entries write, then every cost they write. An
/// amount the parser filled in, an automatic posting's and a balance
/// assertion's don't count.
fn style_amounts(txns: &[Transaction]) -> impl Iterator<Item = (&Commodity, &AmountStyle)> {
    let written = || {
        txns.iter()
            .flat_map(|txn| &txn.postings)
            .filter(|posting| !posting.elided && posting.generated.is_none())
            .flat_map(|posting| &posting.amounts)
    };
    let amounts = written().map(|amount| (&amount.commodity, &amount.style));
    let costs = written()
        .filter_map(Amount::written_cost)
        .map(|cost| (&cost.amount.commodity, &cost.amount.style));
    amounts.chain(costs)
}

fn find<'a>(
    styles: &'a [(Commodity, NumberStyle)],
    commodity: &Commodity,
) -> Option<&'a NumberStyle> {
    styles
        .iter()
        .find(|(seen, _)| seen == commodity)
        .map(|(_, style)| style)
}

impl WriteStyle {
    /// The style for writing into `journal`'s files: the journal as parsed,
    /// before automatic postings or inferred costs.
    #[must_use]
    pub fn of(journal: &Journal) -> Self {
        let mut styles: Vec<(Commodity, NumberStyle)> = journal
            .commodity_styles
            .iter()
            .map(|(commodity, style)| (commodity.clone(), NumberStyle::of(style, true)))
            .collect();
        let default_mark = journal
            .default_commodity
            .as_ref()
            .and_then(|commodity| find(&styles, commodity))
            .and_then(|style| style.decimal_mark);
        let used = journal
            .prices
            .target_styles()
            .chain(style_amounts(&journal.transactions));
        for (commodity, style) in inferred_styles(used) {
            if find(&styles, &commodity).is_none() {
                styles.push((commodity, style));
            }
        }
        Self {
            journal_mark: journal.decimal_mark,
            default_mark,
            styles,
        }
    }

    /// `amount` in the journal's style for its commodity, else in the style
    /// of the `statement` it comes from.
    fn restyle_one(&self, amount: &mut Amount, statement: &[(Commodity, NumberStyle)]) {
        let known = find(&self.styles, &amount.commodity);
        let style = known.or_else(|| find(statement, &amount.commodity));
        let declared = known.filter(|style| style.declared);
        let mark = self
            .journal_mark
            .or_else(|| declared.and_then(|style| style.decimal_mark))
            .or(self.default_mark)
            .or_else(|| style.and_then(|style| style.decimal_mark))
            .unwrap_or('.');
        amount.style.decimal_mark = Some(mark);
        // A group mark that is also the decimal mark could not be read back.
        amount.style.digit_groups = style
            .and_then(|style| style.digit_groups.clone())
            .filter(|groups| groups.mark != mark);
        if let Some(style) = style {
            amount.style.side = style.side;
            amount.style.spaced = style.spaced;
        }
        amount.commodity_as_written = None;
    }

    fn restyle(&self, amount: &mut Amount, statement: &[(Commodity, NumberStyle)]) {
        self.restyle_one(amount, statement);
        if let Some(cost) = &mut amount.cost {
            self.restyle_one(&mut cost.amount, statement);
        }
    }
}

/// The proposal for `txns` as journal text, the way a dry run shows it and a
/// commit appends it: each entry followed by a blank line, written by core's
/// journal writer in minimal syntax (a posting the rules left without an
/// amount stays without one), in `style` ([`WriteStyle`]).
#[must_use]
pub fn render_entries(txns: &[Transaction], style: &WriteStyle, costs: ImpliedCosts) -> String {
    let statement = inferred_styles(style_amounts(txns));
    let mut out = String::new();
    for txn in txns {
        out.push_str(&crate::edit::format_transaction_grouped(&written(
            txn, style, &statement, costs,
        )));
        out.push('\n');
    }
    out
}

/// `txn` as it is written into the journal.
fn written(
    txn: &Transaction,
    style: &WriteStyle,
    statement: &[(Commodity, NumberStyle)],
    costs: ImpliedCosts,
) -> Transaction {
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
            style.restyle(amount, statement);
        }
        if let Some(assertion) = &mut posting.balance_assertion {
            style.restyle(&mut assertion.amount, statement);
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

/// The balance of `account` itself in `journal`, subaccounts left out: what a
/// balance assertion on it checks, and what `hledger balance '^ACCOUNT$'
/// --flat --no-total` reports. The name is taken literally, never as a query,
/// so `assets:Bank (Chase)` is that account and `checking` is not
/// `assets:checking`. `None` when it has no balance, which the caller reads as
/// zero.
#[must_use]
pub fn account_balance(journal: &Journal, account: &str) -> Option<String> {
    let mut amounts: Vec<Amount> = Vec::new();
    let postings = journal.transactions.iter().flat_map(|txn| &txn.postings);
    for amount in postings
        .filter(|posting| posting.account.0 == account)
        .flat_map(|posting| &posting.amounts)
    {
        match amounts.iter_mut().find(|t| t.commodity == amount.commodity) {
            Some(sum) => {
                sum.quantity = sum.quantity.add(amount.quantity).ok()?;
            }
            None => amounts.push(Amount {
                cost: None,
                lot: None,
                ..amount.clone()
            }),
        }
    }
    amounts.retain(|amount| !amount.quantity.is_zero());
    if amounts.is_empty() {
        return None;
    }
    amounts.sort_by(|a, b| a.commodity.0.cmp(&b.commodity.0));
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
        // A journal that says nothing about `$`: the statement's own mark,
        // as hledger writes it.
        assert!(plain.contains("$-3,50"), "{plain}");
        assert!(plain.ends_with("\n\n"), "{plain:?}");
        // A journal that uses `$` with a decimal point: its mark.
        let point =
            crate::parse_journal("2026-01-01 x\n    a  $1.25\n    b\n", "j").expect("parses");
        let pointed = render_entries(
            &conversion.journal.transactions,
            &WriteStyle::of(&point),
            ImpliedCosts::Explicit,
        );
        assert!(pointed.contains("$-3.50"), "{pointed}");
    }

    #[test]
    fn the_journals_decimal_mark_directive_beats_the_statements_mark() {
        // hledger itself writes `$-3.50` here, which it then reads back
        // under `decimal-mark ,` as 350.
        let text = proposal_for("decimal-mark ,\n", "2026-01-02,Coffee,-3.50\n");
        assert_eq!(bank_amounts(&text), ["$-3,50"]);
        reads_back("decimal-mark ,\n", &text, &[Dec::new(-350, 2)]);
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
            "2026-02-01 Exchange\n    assets:usd  $-1,000.00 @@ 925,50 EUR\n    \
             assets:eur  925,50 EUR\n\n\
             2026-02-02 Again\n    assets:usd  $-2,500. @@ 2.300, EUR\n    \
             assets:eur  2.300, EUR\n\n"
        );
        assert_eq!(
            two_commodities(rows, ImpliedCosts::Implicit),
            "2026-02-01 Exchange\n    assets:usd  $-1,000.00\n    assets:eur  925,50 EUR\n\n\
             2026-02-02 Again\n    assets:usd  $-2,500.\n    assets:eur  2.300, EUR\n\n"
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

    /// The amounts of an exchange statement in currencies `from` and `to`,
    /// as written for a journal that reads `target`.
    fn exchange_for(target: &str, from: &str, to: &str) -> String {
        let rules = format!(
            "fields date, description, from, to\n\
             account1 assets:from\namount1 %from\ncurrency1 {from}\n\
             account2 assets:to\namount2 %to\ncurrency2 {to}\n"
        );
        let conversion = exec::convert(
            Path::new("fx.csv"),
            b"2026-02-01,Exchange,-1000.00,925.50\n2026-02-03,Back,1234.56,-1100.00\n",
            Path::new("fx.csv.rules"),
            &mut |_: &Path| Ok(rules.clone()),
        )
        .expect("converts");
        let journal = crate::parse_journal(target, "j").expect("parses");
        render_entries(
            &conversion.journal.transactions,
            &WriteStyle::of(&journal),
            ImpliedCosts::Explicit,
        )
    }

    /// Each posting's amount, as written.
    fn written_amounts(text: &str) -> Vec<&str> {
        text.lines()
            .filter(|line| line.starts_with("    "))
            .filter_map(|line| line.trim().split_once("  "))
            .map(|(_, amount)| amount.trim())
            .collect()
    }

    /// `text` appended to `target` reads back as the exchange statement.
    fn exchange_reads_back(target: &str, text: &str) {
        let journal = crate::parse_journal(&format!("{target}\n{text}"), "j").expect("parses");
        let read: Vec<Dec> = journal
            .transactions
            .iter()
            .filter(|txn| txn.date.as_str() >= "2026-02-01")
            .flat_map(|txn| &txn.postings)
            .map(|posting| posting.amounts[0].quantity.normalized())
            .collect();
        let expected: Vec<Dec> = [-100_000, 92_550, 123_456, -110_000]
            .map(|mantissa| Dec::new(mantissa, 2).normalized())
            .to_vec();
        assert_eq!(read, expected, "{text}");
    }

    /// Each case: the target journal, the statement's currencies, and the
    /// amounts `hledger import` (2.0.99) wrote for it.
    const SYMBOL_CASES: [(&str, &str, &str, [&str; 4]); 11] = [
        // Declared: the directive's side and spacing, also in a cost and
        // beside a minus sign.
        (
            "commodity $1,000.00\ncommodity 1.000,00 EUR\n",
            "$",
            "EUR",
            [
                "$-1,000.00 @@ 925,50 EUR",
                "925,50 EUR",
                "$1,234.56 @@ 1.100,00 EUR",
                "-1.100,00 EUR",
            ],
        ),
        (
            "commodity $ 1,000.00\ncommodity EUR 1,000.00\n",
            "$",
            "EUR",
            [
                "$ -1,000.00 @@ EUR 925.50",
                "EUR 925.50",
                "$ 1,234.56 @@ EUR 1,100.00",
                "EUR -1,100.00",
            ],
        ),
        (
            "commodity 1,000.00$\ncommodity EUR1.000,00\n",
            "$",
            "EUR",
            [
                "-1,000.00$ @@ EUR925,50",
                "EUR925,50",
                "1,234.56$ @@ EUR1.100,00",
                "EUR-1.100,00",
            ],
        ),
        (
            "commodity \"XY 1\" 1,000.00\ncommodity 1.000,00 \"AB C\"\n",
            "\"XY 1\"",
            "\"AB C\"",
            [
                "\"XY 1\" -1,000.00 @@ 925,50 \"AB C\"",
                "925,50 \"AB C\"",
                "\"XY 1\" 1,234.56 @@ 1.100,00 \"AB C\"",
                "-1.100,00 \"AB C\"",
            ],
        ),
        // Undeclared: the first amount the journal writes, its mark when it
        // has no groups.
        (
            "2026-01-01 a\n    assets:to  10,00 EUR\n    equity\n\n\
             2026-01-02 b\n    assets:from  USD 5.00\n    equity\n",
            "USD",
            "EUR",
            [
                "USD -1000.00 @@ 925,50 EUR",
                "925,50 EUR",
                "USD 1234.56 @@ 1100,00 EUR",
                "-1100,00 EUR",
            ],
        ),
        // A first `EUR10.00`, then `1.000,00 EUR`: side from the first,
        // groups (and so the mark) from the second.
        (
            "2026-01-01 a\n    assets:to  EUR10.00\n    equity\n\n\
             2026-01-02 b\n    assets:to  1.000,00 EUR\n    equity\n",
            "$",
            "EUR",
            [
                "$-1000.00 @@ EUR925,50",
                "EUR925,50",
                "$1234.56 @@ EUR1.100,00",
                "EUR-1.100,00",
            ],
        ),
        // `P` prices count before any posting, wherever they are.
        (
            "2026-01-02 a\n    assets:to  EUR5,00\n    equity\n\nP 2026-01-03 $ 0,90 EUR\n",
            "$",
            "EUR",
            [
                "$-1000.00 @@ 925,50 EUR",
                "925,50 EUR",
                "$1234.56 @@ 1100,00 EUR",
                "-1100,00 EUR",
            ],
        ),
        // Costs count after every posting amount; assertions not at all.
        (
            "2026-01-01 a\n    assets:from  $5 @@ 4 EUR\n    equity\n\n\
             2026-01-02 b\n    assets:to  0 = 0,00 EUR\n\n\
             2026-01-03 c\n    assets:to  EUR 5,00\n    equity\n",
            "$",
            "EUR",
            [
                "$-1000.00 @@ EUR 925,50",
                "EUR 925,50",
                "$1234.56 @@ EUR 1100,00",
                "EUR -1100,00",
            ],
        ),
        // Space groups imply a decimal point, as hledger infers it.
        (
            "2026-01-01 a\n    assets:from  1 000,00 kr\n    equity\n",
            "kr",
            "EUR",
            [
                "-1 000.00 kr @@ EUR925.50",
                "EUR925.50",
                "1 234.56 kr @@ EUR1100.00",
                "EUR-1100.00",
            ],
        ),
        // Unknown to the journal: the statement's own (`currency` puts the
        // symbol on the left, unspaced).
        (
            "",
            "$",
            "EUR",
            [
                "$-1000.00 @@ EUR925.50",
                "EUR925.50",
                "$1234.56 @@ EUR1100.00",
                "EUR-1100.00",
            ],
        ),
        // A `D` style is the one hledger reads undeclared amounts with, so
        // its decimal comma beats the statement's point (hledger itself
        // writes `$-1000.00` here and reads it back as 100000).
        (
            "D EUR 1.000,00\n\n2026-01-02 a\n    assets:to  5,00 EUR\n    equity\n",
            "$",
            "EUR",
            [
                "$-1000,00 @@ EUR 925,50",
                "EUR 925,50",
                "$1234,56 @@ EUR 1.100,00",
                "EUR -1.100,00",
            ],
        ),
    ];

    #[test]
    fn the_symbol_goes_where_hledger_import_puts_it() {
        for (target, from, to, expected) in SYMBOL_CASES {
            let text = exchange_for(target, from, to);
            assert_eq!(written_amounts(&text), expected, "{target}");
            exchange_reads_back(target, &text);
        }
    }

    #[test]
    fn an_assertion_is_written_in_its_commodity_style() {
        let conversion = exec::convert(
            Path::new("bank.csv"),
            b"2026-02-01,Pay,-925.50,-925.50\n",
            Path::new("bank.csv.rules"),
            &mut |_: &Path| {
                Ok("fields date, description, amount, balance\ncurrency EUR\n\
                    account1 assets:bank\nbalance1 %balance\n"
                    .to_string())
            },
        )
        .expect("converts");
        let journal = crate::parse_journal("commodity EUR 1.000,00\n", "j").expect("parses");
        let text = render_entries(
            &conversion.journal.transactions,
            &WriteStyle::of(&journal),
            ImpliedCosts::Explicit,
        );
        assert!(text.contains("EUR -925,50  = EUR -925,50"), "{text}");
    }

    #[test]
    fn the_balance_is_the_named_accounts_own() {
        let journal = crate::parse_journal(
            "2026-01-01 a\n    assets:bank:checking  $10.00\n    equity\n\n\
             2026-01-02 b\n    assets:bank:checking:sub  $1\n    assets:bank:other  $-1\n\n\
             2026-01-03 c\n    assets:Bank (Chase)  $7\n    equity\n",
            "j",
        )
        .expect("parses");
        for (account, balance) in [
            ("assets:bank:checking", Some("$10.00")),
            ("assets:Bank (Chase)", Some("$7.00")),
            // Part of a name, or a parent with nothing of its own, is not it.
            ("checking", None),
            ("assets:bank", None),
        ] {
            assert_eq!(
                account_balance(&journal, account).as_deref(),
                balance,
                "{account}"
            );
        }
    }
}
