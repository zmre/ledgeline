//! The allowlist validator: source words in, a typed
//! [`DataSpec`] out, or a reason the words can't be used in a report.
//!
//! Reports travel in repos and are untrusted, so nothing is passed through
//! that isn't named here. hledger's own argument parser (cmdargs) was probed
//! on hledger 2.0 and is matched where reports may use it, and refused where
//! the two could read the same words differently:
//!
//! - **Short clusters** read like cmdargs: no-value letters combine (`-MH`,
//!   `-MTA`), and a value-taking letter takes the rest of the word (`-Tb2026`,
//!   `-bM` is a begin date of `M`) or else the next word. One `=` after the
//!   letter is dropped (`-p=monthly`, `-X=mi`), as cmdargs drops it.
//! - **`-NUM`** is `--depth=NUM`, but only as a word of its own: hledger
//!   reads `-MH2` as an unknown flag `-2`, and so does this.
//! - **`--budget` and `--forecast`** take a value only after `=`. In
//!   `--budget food` the word `food` is a query term, in hledger and here.
//! - **A value-taking flag followed by a flag-like word** (`-p -M`,
//!   `--depth -1`) is refused. hledger is inconsistent there (it takes `-M` as
//!   `-p`'s value but stops `--period -M`, and rewrites `-1` to `--depth=1`
//!   first), so `--period=-M` must be written out.
//! - **Abbreviated long flags** (`--forec`, which cmdargs accepts) are
//!   refused with the full names as a hint.
//! - **Flags a command doesn't take** (`register --budget`) are refused up
//!   front with the reason, rather than left to an hledger error.
//!
//! The canonical forms then leave nothing to interpretation:
//! [`DataSpec::hledger_argv`] writes every flag as `--long` or `--long=value`
//! (so no value can be read as a flag or an args file), query terms after
//! them, and Reporter's own fixed flags last.

pub mod flags;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use thiserror::Error;

pub use flags::{Arity, Commands, FlagDef, ValueCheck};

use crate::text::{has_control, shell_quote};

/// The most characters in one query term or flag value (shared with the AI's
/// `query_terms()`).
pub const MAX_TERM_CHARS: usize = MAX_QUERY_TERM_LEN;

/// The most words a source may have, after args files are expanded.
pub const MAX_WORDS: usize = 256;

/// The flags Reporter always passes hledger, after the spec's own words and
/// before the `-f` per journal.
pub const FIXED_HLEDGER_ARGS: [&str; 5] = ["--no-conf", "--pager=n", "--color=n", "-O", "json"];

/// A validated data source: an hledger report or one of Reporter's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataSpec {
    /// An allowed hledger command.
    Hledger(HledgerSpec),
    /// A Reporter report command, computed by core.
    Native(NativeSpec),
}

impl DataSpec {
    /// Validate source words (already shell-split and with `@file.args`
    /// expanded; see [`crate::grammar::BlockBody::data_spec`]).
    ///
    /// A leading `hledger` word is dropped, so a command copied from a
    /// terminal works.
    ///
    /// # Errors
    /// [`SpecError`] naming the first word that isn't allowed, and why.
    pub fn from_words<S: AsRef<str>>(words: &[S]) -> Result<Self, SpecError> {
        let words: Vec<&str> = words.iter().map(AsRef::as_ref).collect();
        let words = match words.split_first() {
            Some((&"hledger", rest)) => rest,
            _ => &words[..],
        };
        if words.len() > MAX_WORDS {
            return Err(SpecError::TooManyWords);
        }
        let Some((&first, rest)) = words.split_first() else {
            return Err(SpecError::Empty);
        };
        if first.starts_with('-') {
            return Err(SpecError::FlagFirst(shown(first)));
        }
        if let Some(command) = HledgerCommand::from_word(first) {
            let (flags, query) = parse_args(rest, command.applies(), command.name())?;
            return Ok(Self::Hledger(HledgerSpec {
                command,
                flags,
                query,
            }));
        }
        if let Some(spec) = NativeSpec::parse(first, rest)? {
            return Ok(Self::Native(spec));
        }
        Err(refuse_command(first))
    }

    /// The argv to run hledger with, or `None` for a Reporter command
    /// (computed by core, never by hledger).
    #[must_use]
    pub fn hledger_argv(&self, journals: &[PathBuf]) -> Option<Vec<OsString>> {
        match self {
            Self::Hledger(spec) => Some(spec.hledger_argv(journals)),
            Self::Native(_) => None,
        }
    }

    /// A canonical source line that [`DataSpec::from_words`] (through
    /// `shlex::split`) reads back as this same spec.
    #[must_use]
    pub fn to_source_string(&self) -> String {
        match self {
            Self::Hledger(spec) => spec.to_source_string(),
            Self::Native(spec) => spec.to_source_string(),
        }
    }

    /// The flags, in source order (for a Reporter command, the shared ones).
    #[must_use]
    pub fn flags(&self) -> &[FlagUse] {
        match self {
            Self::Hledger(spec) => &spec.flags,
            Self::Native(spec) => &spec.flags,
        }
    }

    /// The query terms, in source order.
    #[must_use]
    pub fn query(&self) -> &[String] {
        match self {
            Self::Hledger(spec) => &spec.query,
            Self::Native(spec) => &spec.query,
        }
    }
}

/// Flags that only shape a summary (its columns, its depth): a list of
/// transactions drops them.
const SUMMARY_ONLY_FLAGS: [&str; 7] = [
    "daily",
    "weekly",
    "monthly",
    "quarterly",
    "yearly",
    "depth",
    "drop",
];

impl DataSpec {
    /// The `print` that lists the transactions behind this report
    /// ("Show entries"): the same query terms and every flag `print` takes
    /// (period, status, valuation…), the rest (intervals, depth, layout)
    /// dropped. A compound report keeps to its own sections (`type:RX` for
    /// an income statement, `type:ALE` for a balance sheet, `type:C` for
    /// cash flow). The words go through [`DataSpec::from_words`] again, so
    /// the result is exactly as allowed as anything typed in a block.
    /// `None` for Reporter's own commands, which have no transactions to list.
    ///
    /// A **historical** report (`bs`, `bse`, or `-H`) shows balances that
    /// include everything before its start, so a `-b` start would list none
    /// of the entries behind them: it is dropped, and the list starts at the
    /// beginning of the journal. A `-p` period can't be cut down to its end,
    /// so it stays; [`DataSpec::entries_note`] says what either means.
    #[must_use]
    pub fn entries(&self) -> Option<Result<Self, SpecError>> {
        let Self::Hledger(spec) = self else {
            return None;
        };
        let historical = spec.is_historical();
        let mut words: Vec<String> = vec![HledgerCommand::Print.name().to_string()];
        words.extend(
            spec.flags
                .iter()
                .filter(|f| f.flag.applies.contains(Commands::PRINT))
                .filter(|f| !SUMMARY_ONLY_FLAGS.contains(&f.flag.long))
                .filter(|f| !(historical && f.flag.long == "begin"))
                .map(FlagUse::canonical),
        );
        let section = match spec.command {
            HledgerCommand::IncomeStatement => Some("type:RX"),
            HledgerCommand::BalanceSheet | HledgerCommand::BalanceSheetEquity => Some("type:ALE"),
            HledgerCommand::Cashflow => Some("type:C"),
            _ => None,
        };
        words.extend(section.map(str::to_string));
        words.extend(spec.query.iter().cloned());
        Some(Self::from_words(&words))
    }

    /// What Show entries can't make the list say by itself, or `None`: for a
    /// historical report with a start date, that its balances also include
    /// what came before. See [`DataSpec::entries`].
    #[must_use]
    pub fn entries_note(&self) -> Option<&'static str> {
        let Self::Hledger(spec) = self else {
            return None;
        };
        if !spec.is_historical() {
            return None;
        }
        let has = |long: &str| spec.flags.iter().any(|f| f.flag.long == long);
        if has("period") {
            Some(
                "These balances include everything before the period, but only the \
                 period's entries are listed.",
            )
        } else if has("begin") {
            Some(
                "These balances include everything before the start date, so the \
                 entries are listed from the beginning of the journal.",
            )
        } else {
            None
        }
    }
}

/// The hledger commands reports may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HledgerCommand {
    /// `balance`, `bal`.
    Balance,
    /// `register`, `reg`.
    Register,
    /// `aregister`, `areg`.
    Aregister,
    /// `print`.
    Print,
    /// `balancesheet`, `bs`.
    BalanceSheet,
    /// `balancesheetequity`, `bse`.
    BalanceSheetEquity,
    /// `incomestatement`, `is`.
    IncomeStatement,
    /// `cashflow`, `cf`.
    Cashflow,
}

impl HledgerCommand {
    /// Every allowed command.
    pub const ALL: [Self; 8] = [
        Self::Balance,
        Self::Register,
        Self::Aregister,
        Self::Print,
        Self::BalanceSheet,
        Self::BalanceSheetEquity,
        Self::IncomeStatement,
        Self::Cashflow,
    ];

    /// Its full name, which the canonical forms use.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Balance => "balance",
            Self::Register => "register",
            Self::Aregister => "aregister",
            Self::Print => "print",
            Self::BalanceSheet => "balancesheet",
            Self::BalanceSheetEquity => "balancesheetequity",
            Self::IncomeStatement => "incomestatement",
            Self::Cashflow => "cashflow",
        }
    }

    /// Its short alias, if it has one.
    #[must_use]
    pub const fn alias(self) -> Option<&'static str> {
        match self {
            Self::Balance => Some("bal"),
            Self::Register => Some("reg"),
            Self::Aregister => Some("areg"),
            Self::Print => None,
            Self::BalanceSheet => Some("bs"),
            Self::BalanceSheetEquity => Some("bse"),
            Self::IncomeStatement => Some("is"),
            Self::Cashflow => Some("cf"),
        }
    }

    /// The command a word names. Case matters, as it does to hledger.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|c| c.name() == word || c.alias() == Some(word))
    }

    /// The flag group it belongs to.
    #[must_use]
    pub const fn applies(self) -> Commands {
        match self {
            Self::Balance => Commands::BALANCE,
            Self::Register | Self::Aregister => Commands::REGISTER,
            Self::Print => Commands::PRINT,
            Self::BalanceSheet
            | Self::BalanceSheetEquity
            | Self::IncomeStatement
            | Self::Cashflow => Commands::COMPOUND,
        }
    }
}

/// One flag as used: which flag, and its value if it takes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlagUse {
    /// The flag.
    pub flag: &'static FlagDef,
    /// Its value: always `Some` for a value-taking flag, `None` for a
    /// no-value one, either for `--budget[=DESC]`/`--forecast[=P]`.
    pub value: Option<String>,
}

impl FlagUse {
    /// The one argv word: `--long` or `--long=value`.
    #[must_use]
    pub fn canonical(&self) -> String {
        match &self.value {
            Some(value) => format!("--{}={value}", self.flag.long),
            None => format!("--{}", self.flag.long),
        }
    }

    /// As written in a canonical source line (the value shell-quoted).
    fn source(&self) -> String {
        match &self.value {
            Some(value) => format!("--{}={}", self.flag.long, shell_quote(value, false)),
            None => format!("--{}", self.flag.long),
        }
    }
}

/// An allowed hledger report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HledgerSpec {
    /// The command.
    pub command: HledgerCommand,
    /// Its flags, in source order (order matters to hledger: the last `-b`
    /// wins, aliases apply in turn).
    pub flags: Vec<FlagUse>,
    /// Its query terms, in source order.
    pub query: Vec<String>,
}

impl HledgerSpec {
    /// Whether its balances are historical — they include everything before
    /// the report's start: `bs`/`bse` unless told otherwise, or `-H`. The
    /// last of `-H`/`--cumulative`/`--change` wins, as on hledger's command
    /// line.
    #[must_use]
    pub fn is_historical(&self) -> bool {
        let chosen = self
            .flags
            .iter()
            .rev()
            .find(|f| matches!(f.flag.long, "historical" | "cumulative" | "change"))
            .map(|f| f.flag.long);
        match chosen {
            Some(long) => long == "historical",
            None => matches!(
                self.command,
                HledgerCommand::BalanceSheet | HledgerCommand::BalanceSheetEquity
            ),
        }
    }

    /// The argv to run hledger with: the command, the flags, the query
    /// terms, then `--no-conf --pager=n --color=n -O json` and one `-f` per
    /// journal.
    #[must_use]
    pub fn hledger_argv(&self, journals: &[PathBuf]) -> Vec<OsString> {
        let words = std::iter::once(self.command.name().to_string())
            .chain(self.flags.iter().map(FlagUse::canonical))
            .chain(self.query.iter().cloned())
            .chain(FIXED_HLEDGER_ARGS.iter().map(|s| (*s).to_string()))
            .map(OsString::from);
        let files = journals
            .iter()
            .flat_map(|journal| [OsString::from("-f"), journal_arg(journal)]);
        words.chain(files).collect()
    }

    /// A canonical source line that reads back as this spec.
    #[must_use]
    pub fn to_source_string(&self) -> String {
        source_line(self.command.name(), &[], &self.flags, &self.query)
    }
}

/// A journal path as hledger's `-f` value. One that starts with `-` or `@`
/// (only possible when relative) gets a `./` prefix so hledger can't read it
/// as a flag or an args file. A plain prefix, not `Path::join`, so it is
/// `./` on Windows too (hledger takes either separator there).
fn journal_arg(journal: &Path) -> OsString {
    let text = journal.as_os_str().to_string_lossy();
    if text.starts_with('-') || text.starts_with('@') {
        let mut guarded = OsString::from("./");
        guarded.push(journal.as_os_str());
        guarded
    } else {
        journal.as_os_str().to_owned()
    }
}

fn source_line(command: &str, own: &[String], flags: &[FlagUse], query: &[String]) -> String {
    std::iter::once(command.to_string())
        .chain(own.iter().cloned())
        .chain(flags.iter().map(FlagUse::source))
        .chain(query.iter().map(|t| shell_quote(t, true).into_owned()))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Receivable or payable, for `aging` and `balances`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// What customers owe.
    Receivable,
    /// What is owed to vendors.
    Payable,
}

impl Side {
    const fn word(self) -> &'static str {
        match self {
            Self::Receivable => "receivable",
            Self::Payable => "payable",
        }
    }

    /// The party a side is grouped by unless `--by` says otherwise.
    #[must_use]
    pub const fn default_party(self) -> Party {
        match self {
            Self::Receivable => Party::Customer,
            Self::Payable => Party::Vendor,
        }
    }
}

/// Who `--by` groups open items by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Party {
    /// The `customer:` tag.
    Customer,
    /// The `vendor:` tag (or payee).
    Vendor,
}

impl Party {
    const fn word(self) -> &'static str {
        match self {
            Self::Customer => "customer",
            Self::Vendor => "vendor",
        }
    }
}

/// The aging buckets when `--buckets` isn't given (QuickBooks' default).
pub const DEFAULT_BUCKETS: [u32; 3] = [30, 60, 90];

/// The most aging buckets.
pub const MAX_BUCKETS: usize = 12;

/// Reporter's own report commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeCommand {
    /// `aging receivable|payable [--by customer|vendor] [--buckets 30,60,90] [--detail]`.
    Aging {
        /// Which side.
        side: Side,
        /// Grouped by (defaults to the side's usual party).
        by: Party,
        /// Day boundaries, strictly increasing.
        buckets: Vec<u32>,
        /// One row per open item instead of a summary.
        detail: bool,
    },
    /// `balances receivable|payable --by customer|vendor [--detail]`.
    Balances {
        /// Which side.
        side: Side,
        /// Grouped by (defaults to the side's usual party).
        by: Party,
        /// One row per open item instead of a summary.
        detail: bool,
    },
    /// `statement cashflow`.
    StatementCashflow,
    /// `ledger [ACCTS]`: the accounts are its query terms.
    Ledger,
    /// `trial-balance`.
    TrialBalance,
    /// `insights`.
    Insights,
    /// `saas`.
    Saas,
    /// `subscriptions`.
    Subscriptions,
    /// `holdings`.
    Holdings,
    /// `gains`.
    Gains,
    /// `unbilled time`.
    UnbilledTime,
}

/// A command word of Reporter's, its flag group, and the subject words it
/// needs after it.
struct NativeWord {
    word: &'static str,
    group: Commands,
    subjects: &'static [&'static str],
}

const NATIVE_WORDS: &[NativeWord] = &[
    NativeWord {
        word: "aging",
        group: Commands::AGING,
        subjects: &["receivable", "payable"],
    },
    NativeWord {
        word: "balances",
        group: Commands::BALANCES,
        subjects: &["receivable", "payable"],
    },
    NativeWord {
        word: "statement",
        group: Commands::NATIVE_OTHER,
        subjects: &["cashflow"],
    },
    NativeWord {
        word: "unbilled",
        group: Commands::NATIVE_OTHER,
        subjects: &["time"],
    },
    NativeWord {
        word: "ledger",
        group: Commands::NATIVE_OTHER,
        subjects: &[],
    },
    NativeWord {
        word: "trial-balance",
        group: Commands::NATIVE_OTHER,
        subjects: &[],
    },
    NativeWord {
        word: "insights",
        group: Commands::NATIVE_OTHER,
        subjects: &[],
    },
    NativeWord {
        word: "saas",
        group: Commands::NATIVE_OTHER,
        subjects: &[],
    },
    NativeWord {
        word: "subscriptions",
        group: Commands::NATIVE_OTHER,
        subjects: &[],
    },
    NativeWord {
        word: "holdings",
        group: Commands::NATIVE_OTHER,
        subjects: &[],
    },
    NativeWord {
        word: "gains",
        group: Commands::NATIVE_OTHER,
        subjects: &[],
    },
];

/// A Reporter report command with its shared flags and query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeSpec {
    /// The command and its own options.
    pub command: NativeCommand,
    /// The shared period, interval, status and `--pivot` flags, in order.
    pub flags: Vec<FlagUse>,
    /// Query terms (for `ledger`, the accounts).
    pub query: Vec<String>,
}

impl NativeSpec {
    /// `Ok(None)` when `word` isn't one of Reporter's commands.
    fn parse(word: &str, rest: &[&str]) -> Result<Option<Self>, SpecError> {
        let Some(native) = NATIVE_WORDS.iter().find(|n| n.word == word) else {
            return Ok(None);
        };
        let (subject, rest) = match native.subjects {
            [] => (None, rest),
            subjects => {
                let expected = || subjects.join(" or ");
                let Some((&subject, rest)) =
                    rest.split_first().filter(|(s, _)| !s.starts_with('-'))
                else {
                    return Err(SpecError::MissingSubject {
                        command: native.word,
                        expected: expected(),
                    });
                };
                if !subjects.contains(&subject) {
                    return Err(SpecError::BadSubject {
                        command: native.word,
                        got: shown(subject),
                        expected: expected(),
                    });
                }
                (Some(subject), rest)
            }
        };
        let (all, query) = parse_args(rest, native.group, native.word)?;
        let mut own = Own::default();
        let mut flags = Vec::with_capacity(all.len());
        for used in all {
            match used.flag.long {
                "by" => set_once(&mut own.by, used)?,
                "buckets" => set_once(&mut own.buckets, used)?,
                "detail" => set_once(&mut own.detail, used)?,
                _ => flags.push(used),
            }
        }
        let side = match subject {
            Some("payable") => Side::Payable,
            _ => Side::Receivable,
        };
        let by =
            own.by
                .as_ref()
                .and_then(|u| u.value.as_deref())
                .map_or(side.default_party(), |v| {
                    if v == "vendor" {
                        Party::Vendor
                    } else {
                        Party::Customer
                    }
                });
        let detail = own.detail.is_some();
        let command = match native.word {
            "aging" => NativeCommand::Aging {
                side,
                by,
                buckets: own
                    .buckets
                    .as_ref()
                    .and_then(|u| u.value.as_deref())
                    .map_or_else(|| DEFAULT_BUCKETS.to_vec(), parse_buckets_unchecked),
                detail,
            },
            "balances" => NativeCommand::Balances { side, by, detail },
            "statement" => NativeCommand::StatementCashflow,
            "unbilled" => NativeCommand::UnbilledTime,
            "ledger" => NativeCommand::Ledger,
            "trial-balance" => NativeCommand::TrialBalance,
            "insights" => NativeCommand::Insights,
            "saas" => NativeCommand::Saas,
            "subscriptions" => NativeCommand::Subscriptions,
            "holdings" => NativeCommand::Holdings,
            _ => NativeCommand::Gains,
        };
        Ok(Some(Self {
            command,
            flags,
            query,
        }))
    }

    /// A canonical source line that reads back as this spec. Options at
    /// their defaults are left out.
    #[must_use]
    pub fn to_source_string(&self) -> String {
        let mut own: Vec<String> = Vec::new();
        let (word, subject) = match &self.command {
            NativeCommand::Aging {
                side,
                by,
                buckets,
                detail,
            } => {
                push_party(&mut own, *side, *by);
                if buckets[..] != DEFAULT_BUCKETS {
                    let list: Vec<String> = buckets.iter().map(u32::to_string).collect();
                    own.push(format!("--buckets={}", list.join(",")));
                }
                if *detail {
                    own.push("--detail".to_string());
                }
                ("aging", Some(side.word()))
            }
            NativeCommand::Balances { side, by, detail } => {
                push_party(&mut own, *side, *by);
                if *detail {
                    own.push("--detail".to_string());
                }
                ("balances", Some(side.word()))
            }
            NativeCommand::StatementCashflow => ("statement", Some("cashflow")),
            NativeCommand::UnbilledTime => ("unbilled", Some("time")),
            NativeCommand::Ledger => ("ledger", None),
            NativeCommand::TrialBalance => ("trial-balance", None),
            NativeCommand::Insights => ("insights", None),
            NativeCommand::Saas => ("saas", None),
            NativeCommand::Subscriptions => ("subscriptions", None),
            NativeCommand::Holdings => ("holdings", None),
            NativeCommand::Gains => ("gains", None),
        };
        let head = match subject {
            Some(subject) => format!("{word} {subject}"),
            None => word.to_string(),
        };
        source_line(&head, &own, &self.flags, &self.query)
    }
}

fn push_party(own: &mut Vec<String>, side: Side, by: Party) {
    if by != side.default_party() {
        own.push(format!("--by={}", by.word()));
    }
}

/// The own options of a Reporter command, each allowed once.
#[derive(Default)]
struct Own {
    by: Option<FlagUse>,
    buckets: Option<FlagUse>,
    detail: Option<FlagUse>,
}

fn set_once(slot: &mut Option<FlagUse>, used: FlagUse) -> Result<(), SpecError> {
    if slot.is_some() {
        return Err(SpecError::Repeated {
            flag: format!("--{}", used.flag.long),
        });
    }
    *slot = Some(used);
    Ok(())
}

/// `--buckets` after [`check_value`] has passed it.
fn parse_buckets_unchecked(value: &str) -> Vec<u32> {
    value.split(',').filter_map(|n| n.parse().ok()).collect()
}

/// Split the words after a command into flags and query terms, for a
/// command in `group` (named `command` in messages).
fn parse_args(
    words: &[&str],
    group: Commands,
    command: &'static str,
) -> Result<(Vec<FlagUse>, Vec<String>), SpecError> {
    let mut flags = Vec::new();
    let mut query = Vec::new();
    let mut words = words.iter().copied();
    let mut options_done = false;
    while let Some(word) = words.next() {
        if word == "--" && !options_done {
            // hledger's end of options: every later word is a query term
            // (and still checked as one). The canonical forms don't need it.
            options_done = true;
        } else if options_done || !word.starts_with('-') || word == "-" {
            check_query_term(word).map_err(|reason| SpecError::BadQueryTerm {
                term: shown(word),
                reason,
            })?;
            query.push(literal_symbol(word));
        } else if let Some(long) = word.strip_prefix("--") {
            let (name, inline) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (long, None),
            };
            let def = long_flag(name)?;
            let shown_flag = format!("--{name}");
            check_applies(def, group, command)?;
            let value = match (def.arity, inline) {
                (Arity::None, Some(_)) => {
                    return Err(SpecError::UnexpectedValue { flag: shown_flag });
                }
                (Arity::None, None) => None,
                (Arity::Optional, inline) => inline.map(str::to_string),
                (Arity::Required, Some(inline)) => Some(inline.to_string()),
                (Arity::Required, None) => Some(next_value(&mut words, &shown_flag)?),
            };
            flags.push(checked(def, value, &shown_flag)?);
        } else {
            let cluster = &word[1..];
            if cluster.bytes().all(|b| b.is_ascii_digit()) {
                // `-NUM`, hledger's spelling of `--depth=NUM`.
                let def = flags::depth();
                check_applies(def, group, command)?;
                flags.push(checked(def, Some(cluster.to_string()), word)?);
                continue;
            }
            for (at, letter) in cluster.char_indices() {
                let shown_flag = format!("-{letter}");
                if let Some(refused) = flags::refused_short(letter) {
                    return Err(SpecError::RefusedFlag {
                        flag: shown_flag,
                        reason: refused.reason,
                    });
                }
                let def = flags::by_short(letter)
                    .ok_or_else(|| SpecError::UnknownFlag(shown(&shown_flag)))?;
                check_applies(def, group, command)?;
                if def.arity == Arity::Required {
                    let attached = &cluster[at + letter.len_utf8()..];
                    let value = if attached.is_empty() {
                        next_value(&mut words, &shown_flag)?
                    } else {
                        // cmdargs drops one `=` here: `-p=monthly`.
                        attached.strip_prefix('=').unwrap_or(attached).to_string()
                    };
                    flags.push(checked(def, Some(value), &shown_flag)?);
                    break;
                }
                flags.push(FlagUse {
                    flag: def,
                    value: None,
                });
            }
        }
    }
    Ok((flags, query))
}

/// The allowed flag `--name`, or why not.
fn long_flag(name: &str) -> Result<&'static FlagDef, SpecError> {
    if let Some(def) = flags::by_long(name) {
        return Ok(def);
    }
    if let Some(refused) = flags::refused_long(name) {
        return Err(SpecError::RefusedFlag {
            flag: format!("--{name}"),
            reason: refused.reason,
        });
    }
    let candidates = flags::abbreviates(name);
    if !name.is_empty() && !candidates.is_empty() && !flags::OTHER_HLEDGER_FLAGS.contains(&name) {
        return Err(SpecError::Abbreviated {
            given: shown(&format!("--{name}")),
            candidates: candidates
                .iter()
                .map(|c| format!("--{c}"))
                .collect::<Vec<_>>()
                .join(", "),
        });
    }
    Err(SpecError::UnknownFlag(shown(&format!("--{name}"))))
}

fn check_applies(
    def: &'static FlagDef,
    group: Commands,
    command: &'static str,
) -> Result<(), SpecError> {
    if def.applies.contains(group) {
        Ok(())
    } else {
        Err(SpecError::NotForCommand {
            flag: format!("--{}", def.long),
            command,
        })
    }
}

/// The next word as a flag's value. A flag-like or args-file word is
/// refused: hledger reads those inconsistently (see the module docs).
fn next_value<'a>(
    words: &mut impl Iterator<Item = &'a str>,
    flag: &str,
) -> Result<String, SpecError> {
    let value = words.next().ok_or_else(|| SpecError::MissingValue {
        flag: flag.to_string(),
    })?;
    if value.starts_with('-') || value.starts_with('@') {
        return Err(SpecError::ValueLooksLikeFlag {
            flag: flag.to_string(),
            next: shown(value),
        });
    }
    Ok(value.to_string())
}

/// `def` with `value`, once the value passes its checks. A word value is
/// lower-cased (`--by Customer`).
fn checked(def: &'static FlagDef, value: Option<String>, flag: &str) -> Result<FlagUse, SpecError> {
    let value = value
        .map(|v| {
            check_value(def, v).map_err(|reason| SpecError::BadValue {
                flag: flag.to_string(),
                reason,
            })
        })
        .transpose()?;
    Ok(FlagUse { flag: def, value })
}

fn check_value(def: &FlagDef, value: String) -> Result<String, String> {
    if has_control(&value) {
        return Err("it contains a control character".to_string());
    }
    if value.chars().count() > MAX_TERM_CHARS {
        return Err(format!("it is longer than {MAX_TERM_CHARS} characters"));
    }
    if value.is_empty() && def.arity == Arity::Required {
        return Err("it is empty".to_string());
    }
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    match def.check {
        ValueCheck::Any => Ok(value),
        ValueCheck::Count if digits(&value) => Ok(value),
        ValueCheck::Count => Err("expected a whole number".to_string()),
        ValueCheck::Depth => {
            let number = value.rsplit_once('=').map_or(value.as_str(), |(regex, n)| {
                if regex.is_empty() { "" } else { n }
            });
            if digits(number) {
                Ok(value)
            } else {
                Err("expected a number, or ACCOUNTREGEX=NUMBER".to_string())
            }
        }
        ValueCheck::OneOf(words) => {
            let lower = value.to_ascii_lowercase();
            if words.contains(&lower.as_str()) {
                Ok(lower)
            } else {
                Err(format!("expected {}", words.join(" or ")))
            }
        }
        ValueCheck::Buckets => {
            let days: Option<Vec<u32>> = value
                .split(',')
                .map(|n| {
                    if digits(n) && n.len() <= 5 {
                        n.parse().ok()
                    } else {
                        None
                    }
                })
                .collect();
            match days {
                Some(days)
                    if !days.is_empty()
                        && days.len() <= MAX_BUCKETS
                        && days[0] > 0
                        && days.windows(2).all(|w| w[0] < w[1]) =>
                {
                    Ok(value)
                }
                _ => Err(format!(
                    "expected up to {MAX_BUCKETS} increasing day counts, like 30,60,90"
                )),
            }
        }
    }
}

// Query terms follow the shared rules in `ledgeline-core`: the
// same checks the assistant's `hledger` tool applies.
pub use ledgeline_core::hledger::args::{MAX_QUERY_TERM_LEN, QueryTermError, check_query_term};

/// Why a source can't be used in a report.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SpecError {
    /// No words.
    #[error("the block has no source: its first line should be a command such as `balance`")]
    Empty,
    /// More than [`MAX_WORDS`].
    #[error("the source has more than {MAX_WORDS} words")]
    TooManyWords,
    /// A flag where the command should be.
    #[error("the source must start with a command such as `balance`, not `{0}`")]
    FlagFirst(String),
    /// A command hledger has, refused.
    #[error("`{word}` is not supported in reports: {reason}")]
    RefusedCommand {
        /// The command word.
        word: String,
        /// Why.
        reason: &'static str,
    },
    /// An add-on command name.
    #[error("`{0}` is not supported in reports: reports never run hledger add-ons")]
    AddOn(String),
    /// A word that is no command of hledger's or Reporter's.
    #[error(
        "unknown command `{0}`: hledger would look for an add-on named `hledger-{0}` on PATH, and reports never run add-ons"
    )]
    UnknownCommand(String),
    /// A refused flag.
    #[error("`{flag}` is not supported in reports: {reason}")]
    RefusedFlag {
        /// As written.
        flag: String,
        /// Why.
        reason: &'static str,
    },
    /// A flag not in the allowlist.
    #[error("`{0}` is not supported in reports")]
    UnknownFlag(String),
    /// An abbreviated long flag.
    #[error("`{given}` is abbreviated: write the full flag name ({candidates})")]
    Abbreviated {
        /// As written.
        given: String,
        /// The flags it could abbreviate.
        candidates: String,
    },
    /// A flag this command doesn't take.
    #[error("`{flag}` doesn't apply to `{command}`")]
    NotForCommand {
        /// The flag.
        flag: String,
        /// The command.
        command: &'static str,
    },
    /// A value-taking flag at the end.
    #[error("`{flag}` needs a value")]
    MissingValue {
        /// As written.
        flag: String,
    },
    /// A value-taking flag followed by a flag-like word.
    #[error(
        "`{flag}` needs a value, but the next word is `{next}`; write `{flag}={next}` if that is the value"
    )]
    ValueLooksLikeFlag {
        /// As written.
        flag: String,
        /// The next word.
        next: String,
    },
    /// `--flag=value` for a flag that takes none.
    #[error("`{flag}` takes no value")]
    UnexpectedValue {
        /// As written.
        flag: String,
    },
    /// A value that fails its flag's check.
    #[error("bad value for `{flag}`: {reason}")]
    BadValue {
        /// As written.
        flag: String,
        /// Why.
        reason: String,
    },
    /// One of a Reporter command's options, twice.
    #[error("`{flag}` is given twice")]
    Repeated {
        /// The flag.
        flag: String,
    },
    /// A refused query term.
    #[error("bad query term `{term}`: {reason}")]
    BadQueryTerm {
        /// The term (control characters escaped).
        term: String,
        /// Why.
        reason: QueryTermError,
    },
    /// `aging` without `receivable`/`payable`, and so on.
    #[error("`{command}` needs {expected} after it")]
    MissingSubject {
        /// The command.
        command: &'static str,
        /// What it needs.
        expected: String,
    },
    /// `aging sideways`.
    #[error("`{command} {got}`: expected {expected}")]
    BadSubject {
        /// The command.
        command: &'static str,
        /// The word given.
        got: String,
        /// What it takes.
        expected: String,
    },
}

/// hledger commands refused by construction, with why.
const REFUSED_COMMANDS: &[(&str, &str)] = &[
    ("add", "it writes to the journal"),
    ("import", "it writes to the journal"),
    ("get", "it runs importer scripts (data/getdata)"),
    ("run", "it runs commands from a file"),
    ("repl", "it can run shell commands"),
    ("ui", "it starts an interactive app"),
    ("web", "it starts a web server"),
    ("setup", "it checks and changes your hledger setup"),
    ("help", "it shows hledger's manual"),
    ("check", "it checks the journal instead of reporting on it"),
    ("close", "it generates journal entries"),
    ("rewrite", "it generates journal entries"),
    ("demo", "it plays a terminal demo"),
    ("diff", "it compares journal files"),
    ("files", "it lists file paths"),
    ("test", "it runs hledger's own tests"),
];

/// Other hledger built-ins: real commands, just not report sources (yet).
const OTHER_BUILTINS: &[&str] = &[
    "accounts",
    "activity",
    "codes",
    "commodities",
    "descriptions",
    "notes",
    "payees",
    "prices",
    "roi",
    "stats",
    "tags",
];

fn refuse_command(word: &str) -> SpecError {
    if let Some((_, reason)) = REFUSED_COMMANDS.iter().find(|(w, _)| *w == word) {
        return SpecError::RefusedCommand {
            word: word.to_string(),
            reason,
        };
    }
    if OTHER_BUILTINS.contains(&word) {
        return SpecError::RefusedCommand {
            word: word.to_string(),
            reason: "it is not one of the report commands (balance, register, aregister, print, bs, bse, is, cf)",
        };
    }
    if word.starts_with("hledger-") {
        return SpecError::AddOn(shown(word));
    }
    SpecError::UnknownCommand(shown(word))
}

/// A word as shown in a message: control characters escaped, cut at 80
/// characters.
fn shown(word: &str) -> String {
    let escaped: String = word.escape_debug().collect();
    match escaped.char_indices().nth(80) {
        Some((at, _)) => format!("{}…", &escaped[..at]),
        None => escaped,
    }
}

#[cfg(test)]
mod tests;

/// `cur:$` (or `not:cur:€`): a currency symbol written as the whole value
/// means that symbol, not a regex. As a regex `$` alone matches only amounts
/// with no commodity, which no one writing `cur:$` wants (Patrick
/// tried `cur:$`, `cur:\$` and `"cur:\\$"`; only the last worked). A value of
/// one non-alphanumeric character is escaped; anything longer is a regex.
fn literal_symbol(word: &str) -> String {
    let (prefix, value) = match word.strip_prefix("not:") {
        Some(rest) => ("not:cur:", rest.strip_prefix("cur:")),
        None => ("cur:", word.strip_prefix("cur:")),
    };
    match value {
        // ASCII punctuation only: `€` and `£` are literal already, and an
        // escaped non-ASCII character is no regex.
        Some(value) if value.len() == 1 && value.chars().all(|c| c.is_ascii_punctuation()) => {
            format!("{prefix}\\{value}")
        }
        _ => word.to_string(),
    }
}
