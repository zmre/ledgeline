//! The flag table: every flag a report may use, with its arity and the
//! commands it applies to, and every flag refused with a reason. Reporter's
//! block validator checks words against it, and [`super::interpret`] gives
//! each allowed flag its meaning, so the allowlist and the meaning live in one
//! place.
//!
//! The applicability sets were read off hledger 2.0 itself: each allowed flag
//! was run against each allowed command, and the ones hledger answered
//! "Unknown flag" for are left out of that command's set. Refusing them here
//! gives the author the reason up front instead of an hledger error later.
//!
//! Reporter's own commands (`aging`, `balances` and the rest) share the
//! period, status and `--pivot` flags, so their groups and their three own
//! flags are in the table too.

/// A set of commands, as bits. hledger's commands are grouped by the flags
/// they take; Reporter's own commands have their own bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Commands(u16);

impl Commands {
    /// `balance`.
    pub const BALANCE: Self = Self(1);
    /// `register` and `aregister`, which take the same flags.
    pub const REGISTER: Self = Self(1 << 1);
    /// `print`.
    pub const PRINT: Self = Self(1 << 2);
    /// `balancesheet`, `balancesheetequity`, `incomestatement`, `cashflow`.
    pub const COMPOUND: Self = Self(1 << 3);
    /// Reporter's `aging`.
    pub const AGING: Self = Self(1 << 4);
    /// Reporter's `balances`.
    pub const BALANCES: Self = Self(1 << 5);
    /// Reporter's other commands, which take only the shared flags.
    pub const NATIVE_OTHER: Self = Self(1 << 6);

    /// Every hledger command.
    pub const HLEDGER: Self = Self(0b1111);
    /// Every Reporter command.
    pub const NATIVE: Self = Self(0b111 << 4);
    /// Everything.
    pub const ALL: Self = Self(Self::HLEDGER.0 | Self::NATIVE.0);

    const fn or(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether `self` includes any of `other`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }
}

/// How a flag takes a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arity {
    /// None (`-M`, `--monthly`).
    None,
    /// Always: `--begin=D`, `--begin D`, `-bD`, `-b D`, `-b=D`.
    Required,
    /// Only after `=`, as hledger's `--budget[=DESC]` and `--forecast[=P]`
    /// ("must be separated by = not space"). `--budget food` is the flag and
    /// a query term, in hledger and here.
    Optional,
}

/// Extra checks on a flag's value, beyond "no control characters".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueCheck {
    /// Anything hledger can be left to judge (dates, periods, regexes).
    Any,
    /// `N` or `REGEX=N`, as hledger's `--depth=DEPTHEXP`.
    Depth,
    /// A whole number.
    Count,
    /// One of these words.
    OneOf(&'static [&'static str]),
    /// Comma-separated whole numbers, strictly increasing (`--buckets`).
    Buckets,
}

/// One allowed flag.
#[derive(Debug, PartialEq, Eq)]
pub struct FlagDef {
    /// The long name without `--`; what the canonical form prints.
    pub long: &'static str,
    /// The one-letter form, if hledger has one we allow.
    pub short: Option<char>,
    /// How it takes a value.
    pub arity: Arity,
    /// The commands it applies to.
    pub applies: Commands,
    /// What its value must look like.
    pub check: ValueCheck,
}

const fn flag(long: &'static str, short: Option<char>, arity: Arity, applies: Commands) -> FlagDef {
    FlagDef {
        long,
        short,
        arity,
        applies,
        check: ValueCheck::Any,
    }
}

const ALL: Commands = Commands::ALL;
const HLEDGER: Commands = Commands::HLEDGER;
const BAL: Commands = Commands::BALANCE;
const BAL_CMP: Commands = Commands::BALANCE.or(Commands::COMPOUND);
const BAL_REG_CMP: Commands = BAL_CMP.or(Commands::REGISTER);
const BAL_REG: Commands = Commands::BALANCE.or(Commands::REGISTER);
const BAL_REG_PRINT: Commands = BAL_REG.or(Commands::PRINT);
const AGING_BALANCES: Commands = Commands::AGING.or(Commands::BALANCES);
const NO: Arity = Arity::None;
const REQ: Arity = Arity::Required;

/// Every allowed flag, plus the flags of Reporter's
/// own commands. Reporter's commands take the period, interval,
/// status and `--pivot` flags ("the same query, period and pivot flags");
/// nothing else of hledger's.
pub static FLAGS: &[FlagDef] = &[
    // Period and interval.
    flag("period", Some('p'), REQ, ALL),
    flag("begin", Some('b'), REQ, ALL),
    flag("end", Some('e'), REQ, ALL),
    flag("daily", Some('D'), NO, ALL),
    flag("weekly", Some('W'), NO, ALL),
    flag("monthly", Some('M'), NO, ALL),
    flag("quarterly", Some('Q'), NO, ALL),
    flag("yearly", Some('Y'), NO, ALL),
    flag("today", None, REQ, ALL),
    // Calculation and accumulation.
    flag("historical", Some('H'), NO, BAL_REG_CMP),
    flag("cumulative", None, NO, BAL_REG_CMP),
    flag("change", None, NO, BAL_CMP),
    flag("valuechange", None, NO, BAL_CMP),
    flag("gain", None, NO, BAL_CMP),
    flag("budget", None, Arity::Optional, BAL),
    flag("count", None, NO, BAL_CMP),
    // hledger's default calculation mode, written out (Patrick, 2026-12-07).
    flag("sum", None, NO, BAL_CMP),
    // Valuation and cost.
    flag("cost", Some('B'), NO, HLEDGER),
    flag("market", Some('V'), NO, HLEDGER),
    flag("exchange", Some('X'), REQ, HLEDGER),
    flag("value", None, REQ, HLEDGER),
    flag("infer-costs", None, NO, HLEDGER),
    flag("infer-equity", None, NO, HLEDGER),
    // Layout and filtering.
    flag("flat", Some('l'), NO, BAL_CMP),
    flag("tree", Some('t'), NO, BAL_CMP),
    FlagDef {
        check: ValueCheck::Depth,
        ..flag("depth", None, REQ, HLEDGER)
    },
    FlagDef {
        check: ValueCheck::Count,
        ..flag("drop", None, REQ, BAL_REG_CMP)
    },
    flag("sort-amount", Some('S'), NO, BAL_CMP),
    flag("percent", Some('%'), NO, BAL_CMP),
    flag("invert", None, NO, BAL_REG_PRINT),
    flag("row-total", Some('T'), NO, BAL_CMP),
    flag("average", Some('A'), NO, BAL_REG_CMP),
    flag("empty", Some('E'), NO, HLEDGER),
    flag("pivot", None, REQ, ALL),
    flag("alias", None, REQ, HLEDGER),
    flag("auto", None, NO, HLEDGER),
    flag("forecast", None, Arity::Optional, HLEDGER),
    flag("related", Some('r'), NO, BAL_REG),
    flag("transpose", None, NO, BAL),
    flag("summary-only", None, NO, BAL_CMP),
    flag("declared", None, NO, BAL_CMP),
    // Allowed 2026-12-07 (Patrick). Scopes measured on hledger 2.0: reg, areg
    // and print reject -N/--no-total; every command takes --lots.
    flag("no-total", Some('N'), NO, BAL_CMP),
    flag("lots", None, NO, HLEDGER),
    flag("cleared", Some('C'), NO, ALL),
    flag("unmarked", Some('U'), NO, ALL),
    flag("pending", Some('P'), NO, ALL),
    flag("real", Some('R'), NO, ALL),
    flag("date2", None, NO, ALL),
    // Reporter's own.
    FlagDef {
        check: ValueCheck::OneOf(&["customer", "vendor"]),
        ..flag("by", None, REQ, AGING_BALANCES)
    },
    FlagDef {
        check: ValueCheck::Buckets,
        ..flag("buckets", None, REQ, Commands::AGING)
    },
    flag("detail", None, NO, AGING_BALANCES),
];

/// The allowed flag with this long name.
#[must_use]
pub fn by_long(name: &str) -> Option<&'static FlagDef> {
    FLAGS.iter().find(|f| f.long == name)
}

/// The allowed flag with this short letter.
#[must_use]
pub fn by_short(letter: char) -> Option<&'static FlagDef> {
    FLAGS.iter().find(|f| f.short == Some(letter))
}

/// The depth flag, which `-NUM` spells.
#[must_use]
pub fn depth() -> &'static FlagDef {
    by_long("depth").unwrap_or_else(|| unreachable!("--depth is in FLAGS"))
}

/// A refused flag and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused {
    /// Its long name without `--`, when it has one.
    pub long: Option<&'static str>,
    /// Its one-letter form, when it has one.
    pub short: Option<char>,
    /// Why reports can't use it.
    pub reason: &'static str,
}

const fn refused(long: Option<&'static str>, short: Option<char>, reason: &'static str) -> Refused {
    Refused {
        long,
        short,
        reason,
    }
}

const INPUT: &str = "Reporter chooses the journal: set `journal:` in the report's frontmatter";
const CONFIG: &str = "Reporter runs hledger without a config file";
const OUTPUT: &str = "Reporter controls hledger's output";
const META: &str = "it shows help or information instead of a report";

/// Every flag refused with a reason.
pub static REFUSED: &[Refused] = &[
    refused(Some("file"), Some('f'), INPUT),
    refused(
        Some("rules"),
        None,
        "CSV rules files can't be used in reports",
    ),
    refused(Some("output-file"), Some('o'), "reports can't write files"),
    refused(
        Some("view"),
        None,
        "reports can't write files or open viewers",
    ),
    refused(Some("conf"), None, CONFIG),
    refused(Some("no-conf"), Some('n'), CONFIG),
    refused(Some("output-format"), Some('O'), OUTPUT),
    refused(Some("pager"), None, OUTPUT),
    refused(Some("color"), None, OUTPUT),
    refused(Some("colour"), None, OUTPUT),
    refused(Some("debug"), None, OUTPUT),
    refused(Some("write-lang"), None, "it writes a file"),
    refused(Some("test"), None, "it runs hledger's own tests"),
    refused(Some("version"), None, META),
    refused(Some("help"), Some('h'), META),
    refused(None, Some('?'), META),
    refused(Some("man"), None, META),
    refused(Some("info"), None, META),
    refused(Some("webman"), None, META),
    refused(Some("examples"), None, META),
    refused(Some("base-url"), None, "it only affects hledger-web's HTML"),
    refused(
        Some("chart"),
        None,
        "Reporter draws its own charts: add a display block",
    ),
    refused(Some("width"), Some('w'), "it only affects terminal output"),
    refused(Some("layout"), None, OUTPUT),
];

/// The refused flag with this long name.
#[must_use]
pub fn refused_long(name: &str) -> Option<&'static Refused> {
    REFUSED.iter().find(|r| r.long == Some(name))
}

/// The refused flag with this short letter.
#[must_use]
pub fn refused_short(letter: char) -> Option<&'static Refused> {
    REFUSED.iter().find(|r| r.short == Some(letter))
}

/// hledger 2.0's other long flags (from `bal`/`reg`/`print`/`bs --help`):
/// real flags reports don't allow. Listed so `--sum` is "not supported"
/// rather than "an abbreviation of `--summary-only`".
pub static OTHER_HLEDGER_FLAGS: &[&str] = &[
    "align-all",
    "all",
    "commodity-style",
    "explicit",
    "export",
    "format",
    "full-names",
    "ignore-assertions",
    "ignore-lots",
    "infer-imbalance",
    "infer-market-prices",
    "lang",
    "locations",
    "match",
    "new",
    "no-elide",
    "period-titles",
    "pretty",
    "round",
    "sort",
    "strict",
    "subreport-titles",
    "title",
    "txn-tolerance",
    "verbose-tags",
];

/// The long names `prefix` abbreviates, allowed or refused. hledger
/// (cmdargs) accepts any unambiguous prefix of a flag; reports must spell
/// flags out, so the message can name the candidates instead.
#[must_use]
pub fn abbreviates(prefix: &str) -> Vec<&'static str> {
    FLAGS
        .iter()
        .map(|f| f.long)
        .chain(REFUSED.iter().filter_map(|r| r.long))
        .filter(|long| long.len() > prefix.len() && long.starts_with(prefix))
        .collect()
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
}

/// The hledger commands reports may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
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

impl Command {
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

    /// Whether it is one of the four compound reports.
    #[must_use]
    pub const fn is_compound(self) -> bool {
        matches!(
            self,
            Self::BalanceSheet | Self::BalanceSheetEquity | Self::IncomeStatement | Self::Cashflow
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_letters_are_unique_across_both_tables() {
        let longs: Vec<&str> = FLAGS
            .iter()
            .map(|f| f.long)
            .chain(REFUSED.iter().filter_map(|r| r.long))
            .collect();
        let shorts: Vec<char> = FLAGS
            .iter()
            .filter_map(|f| f.short)
            .chain(REFUSED.iter().filter_map(|r| r.short))
            .collect();
        for (i, l) in longs.iter().enumerate() {
            assert!(!longs[i + 1..].contains(l), "--{l} twice");
        }
        for (i, s) in shorts.iter().enumerate() {
            assert!(!shorts[i + 1..].contains(s), "-{s} twice");
        }
    }

    #[test]
    fn every_flag_applies_somewhere() {
        assert!(FLAGS.iter().all(|f| f.applies.contains(Commands::ALL)));
    }
}
