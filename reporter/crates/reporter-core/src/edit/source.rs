//! The block editor's structured source builder (plan 57 §7 "Source"):
//! a block's source as a form (command, accounts, period and interval,
//! pivot, filters, depth, valuation, budget, count, historical) and back.
//!
//! The validator ([`DataSpec::from_words`]) is the one judge: a form is read
//! from a source only when the source validates, and a source built from a
//! form is validated before it is shown, so the editor shows exactly the
//! errors `check` prints. Flags the form has no field for are kept, in
//! canonical spelling, in [`SourceForm::other`]; filter terms (`tag:`,
//! `desc:`, `amt:` …) in [`SourceForm::filters`].
//!
//! Building writes the words people type (`bal expenses -M -b "6 months
//! ago"`), not the canonical argv. An `@file.args` word is expanded when the
//! form is read; building from the form writes its arguments into the block
//! instead (the store then removes the args file if nothing else names it).

use serde::{Deserialize, Serialize};

use crate::blocks::{COMMON_OPTIONS, KINDS, ValueKind};
use crate::grammar::{ArgsResolver, BlockBody, SourceError};
use crate::spec::flags::{Commands, FLAGS};
use crate::spec::{
    DEFAULT_BUCKETS, DataSpec, FlagUse, HledgerCommand, NativeCommand, NativeSpec, Party, Side,
};
use crate::text::shell_quote;

/// A block source as the builder's fields.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SourceForm {
    /// The command: an hledger command's full name (`balance`) or a Reporter
    /// command with its subject (`aging receivable`).
    pub command: String,
    /// Account query terms (`expenses`, `fitness:run`).
    pub accounts: Vec<String>,
    /// Other query terms (`tag:type=trail`, `desc:coffee`, `not:food`).
    pub filters: Vec<String>,
    /// `-b`.
    pub begin: Option<String>,
    /// `-e`.
    pub end: Option<String>,
    /// `-p`.
    pub period: Option<String>,
    /// `daily`, `weekly`, `monthly`, `quarterly` or `yearly`.
    pub interval: Option<String>,
    /// `--pivot`.
    pub pivot: Option<String>,
    /// `--depth`.
    pub depth: Option<String>,
    /// `cost` (`-B`), `market` (`-V`), `exchange` (`-X COMM`) or `value`
    /// (`--value=…`).
    pub valuation: Option<String>,
    /// The commodity for `exchange`, the argument for `value`.
    pub valuation_arg: Option<String>,
    /// `--budget`.
    pub budget: bool,
    /// `--budget=DESC`.
    pub budget_arg: Option<String>,
    /// `--count`.
    pub count: bool,
    /// `-H`.
    pub historical: bool,
    /// `--by` (aging, balances), when not the side's default.
    pub by: Option<String>,
    /// `--buckets` (aging).
    pub buckets: Option<String>,
    /// `--detail` (aging, balances).
    pub detail: bool,
    /// Every other flag, canonical (`--row-total`, `--alias=a=b`).
    pub other: Vec<String>,
    /// The `@file.args` words the source used (read only: building writes
    /// their arguments instead).
    pub args_files: Vec<String>,
}

/// A source read for the editor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadSource {
    /// The form, when the source validates.
    pub form: Option<SourceForm>,
    /// Why it doesn't, as `check` says it.
    pub error: Option<String>,
}

/// A source built from a form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuiltSource {
    /// The source line.
    pub source: String,
    /// Why it doesn't validate, if it doesn't.
    pub error: Option<String>,
}

/// Query-term prefixes that make a term a filter rather than an account.
const FILTER_PREFIXES: &[&str] = &[
    "acct", "amt", "code", "cur", "date", "date2", "depth", "desc", "expr", "note", "payee",
    "real", "status", "tag", "type", "not",
];

/// The intervals and their short flags.
const INTERVALS: &[(&str, &str)] = &[
    ("daily", "-D"),
    ("weekly", "-W"),
    ("monthly", "-M"),
    ("quarterly", "-Q"),
    ("yearly", "-Y"),
];

/// Read `source` (a block's source lines) into a form.
#[must_use]
pub fn read(source: &str, resolver: &dyn ArgsResolver) -> ReadSource {
    let body = BlockBody::parse(source);
    let args_files: Vec<String> = shlex::split(&body.source)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|w| w.strip_prefix('@').map(str::to_string))
        .collect();
    match body.data_spec(resolver) {
        Ok(spec) => ReadSource {
            form: Some(SourceForm {
                args_files,
                ..form_of(&spec)
            }),
            error: None,
        },
        Err(error) => ReadSource {
            form: None,
            error: Some(error.to_string()),
        },
    }
}

/// The form a validated spec reads as.
#[must_use]
pub fn form_of(spec: &DataSpec) -> SourceForm {
    let mut form = SourceForm::default();
    match spec {
        DataSpec::Hledger(spec) => form.command = spec.command.name().to_string(),
        DataSpec::Native(native) => native_fields(native, &mut form),
    }
    for used in spec.flags() {
        take_flag(used, &mut form);
    }
    for term in spec.query() {
        if is_filter(term) {
            form.filters.push(term.clone());
        } else {
            form.accounts.push(term.clone());
        }
    }
    form
}

fn native_fields(native: &NativeSpec, form: &mut SourceForm) {
    let side_word = |side: Side| match side {
        Side::Receivable => "receivable",
        Side::Payable => "payable",
    };
    let party = |side: Side, by: Party| {
        (by != side.default_party()).then(|| match by {
            Party::Customer => "customer".to_string(),
            Party::Vendor => "vendor".to_string(),
        })
    };
    form.command = match &native.command {
        NativeCommand::Aging {
            side,
            by,
            buckets,
            detail,
        } => {
            form.by = party(*side, *by);
            form.detail = *detail;
            if buckets[..] != DEFAULT_BUCKETS {
                form.buckets = Some(
                    buckets
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(","),
                );
            }
            format!("aging {}", side_word(*side))
        }
        NativeCommand::Balances { side, by, detail } => {
            form.by = party(*side, *by);
            form.detail = *detail;
            format!("balances {}", side_word(*side))
        }
        NativeCommand::StatementCashflow => "statement cashflow".to_string(),
        NativeCommand::UnbilledTime => "unbilled time".to_string(),
        NativeCommand::Ledger => "ledger".to_string(),
        NativeCommand::TrialBalance => "trial-balance".to_string(),
        NativeCommand::Insights => "insights".to_string(),
        NativeCommand::Saas => "saas".to_string(),
        NativeCommand::Subscriptions => "subscriptions".to_string(),
        NativeCommand::Holdings => "holdings".to_string(),
        NativeCommand::Gains => "gains".to_string(),
    };
}

fn take_flag(used: &FlagUse, form: &mut SourceForm) {
    let value = used.value.clone();
    match used.flag.long {
        "begin" => form.begin = value,
        "end" => form.end = value,
        "period" => form.period = value,
        long @ ("daily" | "weekly" | "monthly" | "quarterly" | "yearly") => {
            form.interval = Some(long.to_string());
        }
        "pivot" => form.pivot = value,
        "depth" => form.depth = value,
        "cost" | "market" => form.valuation = Some(used.flag.long.to_string()),
        "exchange" | "value" => {
            form.valuation = Some(used.flag.long.to_string());
            form.valuation_arg = value;
        }
        "budget" => {
            form.budget = true;
            form.budget_arg = value;
        }
        "count" => form.count = true,
        "historical" => form.historical = true,
        _ => form.other.push(flag_source(used)),
    }
}

/// A flag as written in a source: `--long` or `--long=value` (quoted).
fn flag_source(used: &FlagUse) -> String {
    match &used.value {
        Some(value) => format!("--{}={}", used.flag.long, shell_quote(value, false)),
        None => format!("--{}", used.flag.long),
    }
}

fn is_filter(term: &str) -> bool {
    let bare = term.strip_prefix('-').unwrap_or(term);
    bare.split_once(':').is_some_and(|(prefix, _)| {
        FILTER_PREFIXES
            .iter()
            .any(|p| p.eq_ignore_ascii_case(prefix))
    })
}

/// The source line a form builds, validated.
#[must_use]
pub fn build(form: &SourceForm) -> BuiltSource {
    let source = source_line(form);
    let error = shlex::split(&source)
        .ok_or(SourceError::Unbalanced)
        .and_then(|words| DataSpec::from_words(&words).map_err(SourceError::from))
        .err()
        .map(|e| e.to_string());
    BuiltSource { source, error }
}

/// The words of a form, joined.
fn source_line(form: &SourceForm) -> String {
    let mut words: Vec<String> = Vec::new();
    let command = form.command.trim();
    let mut command_words = command.split_whitespace();
    if let Some(first) = command_words.next() {
        let word = HledgerCommand::from_word(first)
            .and_then(HledgerCommand::alias)
            .unwrap_or(first);
        words.push(word.to_string());
    }
    words.extend(command_words.map(str::to_string));
    let quoted = |value: &str| shell_quote(value, true).into_owned();
    for account in form.accounts.iter().filter(|a| !a.trim().is_empty()) {
        words.push(quoted(account.trim()));
    }
    if let Some(interval) = &form.interval
        && let Some((_, short)) = INTERVALS.iter().find(|(name, _)| name == interval)
    {
        words.push((*short).to_string());
    }
    let mut value_flag = |flag: &str, value: &Option<String>| {
        if let Some(value) = value.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            words.push(flag.to_string());
            words.push(quoted(value));
        }
    };
    value_flag("-b", &form.begin);
    value_flag("-e", &form.end);
    value_flag("-p", &form.period);
    let mut long = |flag: &str, value: &Option<String>| {
        if let Some(value) = value.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            words.push(format!("--{flag}={}", shell_quote(value, false)));
        }
    };
    long("pivot", &form.pivot);
    long("depth", &form.depth);
    long("by", &form.by);
    long("buckets", &form.buckets);
    match form.valuation.as_deref() {
        Some("cost") => words.push("-B".to_string()),
        Some("market") => words.push("-V".to_string()),
        Some(kind @ ("exchange" | "value")) => {
            let arg = form.valuation_arg.as_deref().map(str::trim).unwrap_or("");
            words.push(format!("--{kind}={}", shell_quote(arg, false)));
        }
        _ => {}
    }
    if form.historical {
        words.push("-H".to_string());
    }
    if form.budget {
        match form
            .budget_arg
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            Some(arg) => words.push(format!("--budget={}", shell_quote(arg, false))),
            None => words.push("--budget".to_string()),
        }
    }
    if form.count {
        words.push("--count".to_string());
    }
    if form.detail {
        words.push("--detail".to_string());
    }
    words.extend(form.other.iter().filter(|w| !w.trim().is_empty()).cloned());
    for filter in form.filters.iter().filter(|f| !f.trim().is_empty()) {
        words.push(quoted(filter.trim()));
    }
    words.join(" ")
}

/// Replace a block body's source lines with `source`, keeping its display
/// blocks as written (and their blank line).
#[must_use]
pub fn with_source(body: &str, source: &str) -> String {
    let lf = body.replace("\r\n", "\n");
    let lines: Vec<&str> = lf.lines().collect();
    let start = lines
        .iter()
        .position(|l| !l.trim().is_empty())
        .unwrap_or(lines.len());
    let end = lines[start..]
        .iter()
        .position(|l| l.trim().is_empty())
        .map_or(lines.len(), |n| start + n);
    let rest = lines[end..].join("\n");
    let rest = rest.trim_start_matches('\n');
    if rest.trim().is_empty() {
        format!("{}\n", source.trim_end())
    } else {
        format!("{}\n\n{}\n", source.trim_end(), rest.trim_end())
    }
}

// ---------------------------------------------------------------------------
// The schema the editor's forms are generated from
// ---------------------------------------------------------------------------

/// Everything the editor's forms are generated from: commands and the flags
/// each takes, display types and their options, period presets.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Schema {
    /// The commands, hledger's first.
    pub commands: Vec<CommandInfo>,
    /// Display types (the registry).
    pub kinds: Vec<KindInfo>,
    /// Options every display type takes.
    pub common_options: Vec<OptionInfo>,
    /// `-p` presets.
    pub periods: Vec<&'static str>,
    /// `-b` presets.
    pub begins: Vec<&'static str>,
    /// The intervals.
    pub intervals: Vec<&'static str>,
}

/// One command for the builder.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandInfo {
    /// As the form holds it (`balance`, `aging receivable`).
    pub name: String,
    /// hledger's short name, if any.
    pub alias: Option<&'static str>,
    /// Computed by Reporter, not hledger.
    pub native: bool,
    /// The long names of every flag it takes.
    pub flags: Vec<&'static str>,
    /// Plain-words description.
    pub label: &'static str,
}

/// One display type.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KindInfo {
    /// Its name.
    pub name: &'static str,
    /// Its own options.
    pub options: Vec<OptionInfo>,
    /// Options outside the schema are fine (Template).
    pub open_options: bool,
    /// The common options it reads (all when absent).
    pub common: Option<Vec<&'static str>>,
}

/// One option.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OptionInfo {
    /// What it does, in a line (`None`: the name says).
    pub help: Option<&'static str>,
    /// `name=`.
    pub name: &'static str,
    /// `bool`, `count`, `number`, `text`, `choice` or `bool-or`.
    pub kind: &'static str,
    /// The words of a choice.
    pub choices: Vec<&'static str>,
    /// What it takes, in words.
    pub describe: String,
}

fn option_info(name: &'static str, kind: ValueKind) -> OptionInfo {
    let (word, choices): (&str, &[&str]) = match kind {
        ValueKind::Bool => ("bool", &[]),
        ValueKind::Count => ("count", &[]),
        ValueKind::Number => ("number", &[]),
        ValueKind::Text => ("text", &[]),
        ValueKind::Choice(words) => ("choice", words),
        ValueKind::BoolOr(words) => ("bool-or", words),
    };
    OptionInfo {
        name,
        kind: word,
        choices: choices.to_vec(),
        describe: kind.describe(),
        help: crate::blocks::option_help(name),
    }
}

/// `-p` presets that hledger reads.
pub const PERIOD_PRESETS: &[&str] = &[
    "this week",
    "last week",
    "this month",
    "last month",
    "this quarter",
    "last quarter",
    "this year",
    "last year",
];

/// `-b` presets that hledger reads.
pub const BEGIN_PRESETS: &[&str] = &[
    "4 weeks ago",
    "12 weeks ago",
    "3 months ago",
    "6 months ago",
    "12 months ago",
    "this year",
    "last year",
];

/// The builder's schema.
#[must_use]
pub fn schema() -> Schema {
    let flags_of = |group: Commands| -> Vec<&'static str> {
        FLAGS
            .iter()
            .filter(|f| f.applies.contains(group))
            .map(|f| f.long)
            .collect()
    };
    let hledger_label = |c: HledgerCommand| match c {
        HledgerCommand::Balance => "Balances and changes of accounts",
        HledgerCommand::Register => "Postings, one per line, with a running total",
        HledgerCommand::Aregister => "One account's transactions and balance",
        HledgerCommand::Print => "Whole transactions",
        HledgerCommand::BalanceSheet => "Balance sheet",
        HledgerCommand::BalanceSheetEquity => "Balance sheet with equity",
        HledgerCommand::IncomeStatement => "Income statement (profit and loss)",
        HledgerCommand::Cashflow => "Cash flows (hledger)",
    };
    let mut commands: Vec<CommandInfo> = HledgerCommand::ALL
        .into_iter()
        .map(|c| CommandInfo {
            name: c.name().to_string(),
            alias: c.alias(),
            native: false,
            flags: flags_of(c.applies()),
            label: hledger_label(c),
        })
        .collect();
    let native: &[(&str, Commands, &str)] = &[
        (
            "aging receivable",
            Commands::AGING,
            "A/R aging: what customers owe, by age",
        ),
        (
            "aging payable",
            Commands::AGING,
            "A/P aging: what you owe, by age",
        ),
        (
            "balances receivable",
            Commands::BALANCES,
            "Customer balances",
        ),
        ("balances payable", Commands::BALANCES, "Vendor balances"),
        (
            "statement cashflow",
            Commands::NATIVE_OTHER,
            "Statement of cash flows",
        ),
        ("ledger", Commands::NATIVE_OTHER, "General ledger"),
        ("trial-balance", Commands::NATIVE_OTHER, "Trial balance"),
        (
            "insights",
            Commands::NATIVE_OTHER,
            "Insights: this period against the last",
        ),
        ("saas", Commands::NATIVE_OTHER, "SaaS metrics by month"),
        ("subscriptions", Commands::NATIVE_OTHER, "Recurring charges"),
        ("holdings", Commands::NATIVE_OTHER, "Investment holdings"),
        ("gains", Commands::NATIVE_OTHER, "Investment gains"),
        (
            "unbilled time",
            Commands::NATIVE_OTHER,
            "Unbilled time by customer",
        ),
    ];
    commands.extend(native.iter().map(|(name, group, label)| CommandInfo {
        name: (*name).to_string(),
        alias: None,
        native: true,
        flags: flags_of(*group),
        label,
    }));
    Schema {
        commands,
        kinds: KINDS
            .iter()
            .map(|k| KindInfo {
                name: k.name,
                options: k
                    .options
                    .iter()
                    .map(|o| option_info(o.name, o.kind))
                    .collect(),
                open_options: k.open_options,
                common: k.common.map(<[&str]>::to_vec),
            })
            .collect(),
        common_options: COMMON_OPTIONS
            .iter()
            .filter(|o| o.name != crate::blocks::ID_OPTION)
            .map(|o| option_info(o.name, o.kind))
            .collect(),
        periods: PERIOD_PRESETS.to_vec(),
        begins: BEGIN_PRESETS.to_vec(),
        intervals: INTERVALS.iter().map(|(name, _)| *name).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::NoArgsFiles;

    fn round_trip(source: &str) -> (SourceForm, String) {
        let read = read(source, &NoArgsFiles);
        let form = read
            .form
            .unwrap_or_else(|| panic!("{source}: {:?}", read.error));
        let built = build(&form);
        assert_eq!(built.error, None, "{source} → {}", built.source);
        (form, built.source)
    }

    #[test]
    fn reads_the_fields() {
        let (form, built) =
            round_trip("bal expenses -M -b \"6 months ago\" --pivot customer -H tag:x=1 -T");
        assert_eq!(form.command, "balance");
        assert_eq!(form.accounts, ["expenses"]);
        assert_eq!(form.filters, ["tag:x=1"]);
        assert_eq!(form.interval.as_deref(), Some("monthly"));
        assert_eq!(form.begin.as_deref(), Some("6 months ago"));
        assert_eq!(form.pivot.as_deref(), Some("customer"));
        assert!(form.historical);
        assert_eq!(form.other, ["--row-total"]);
        assert_eq!(
            built,
            "bal expenses -M -b \"6 months ago\" --pivot=customer -H --row-total tag:x=1"
        );
    }

    #[test]
    fn native_commands_keep_their_options() {
        let (form, built) =
            round_trip("aging payable --by customer --buckets 15,45 --detail -e 2026-12-01");
        assert_eq!(form.command, "aging payable");
        assert_eq!(form.by.as_deref(), Some("customer"));
        assert_eq!(form.buckets.as_deref(), Some("15,45"));
        assert!(form.detail);
        assert_eq!(
            built,
            "aging payable -e 2026-12-01 --by=customer --buckets=15,45 --detail"
        );
        let (form, _) = round_trip("statement cashflow -M");
        assert_eq!(form.command, "statement cashflow");
    }

    #[test]
    fn valuation_budget_and_count() {
        let (form, built) = round_trip("bal -X USD --budget=food --count -D fitness");
        assert_eq!(form.valuation.as_deref(), Some("exchange"));
        assert_eq!(form.valuation_arg.as_deref(), Some("USD"));
        assert!(form.budget);
        assert_eq!(form.budget_arg.as_deref(), Some("food"));
        assert!(form.count);
        assert_eq!(built, "bal fitness -D --exchange=USD --budget=food --count");
    }

    #[test]
    fn errors_are_the_validators() {
        let read = read("bal --forec", &NoArgsFiles);
        assert!(read.form.is_none());
        assert!(read.error.unwrap().contains("abbreviated"));
        let built = build(&SourceForm {
            command: "register".to_string(),
            budget: true,
            ..SourceForm::default()
        });
        assert_eq!(built.source, "reg --budget");
        assert_eq!(
            built.error.as_deref(),
            Some("`--budget` doesn't apply to `register`")
        );
    }

    #[test]
    fn with_source_keeps_the_displays() {
        assert_eq!(
            with_source("bal x\n\nPie\n  donut\n", "bal y -M"),
            "bal y -M\n\nPie\n  donut\n"
        );
        assert_eq!(with_source("bal x\n", "bal y"), "bal y\n");
        assert_eq!(
            with_source("# note\nbal x\n\nBar", "bal z"),
            "bal z\n\nBar\n"
        );
    }

    #[test]
    fn the_schema_covers_the_registry() {
        let schema = schema();
        assert_eq!(schema.kinds.len(), KINDS.len());
        assert!(
            schema
                .commands
                .iter()
                .any(|c| c.name == "aging receivable" && c.flags.contains(&"buckets"))
        );
        let reg = schema
            .commands
            .iter()
            .find(|c| c.name == "register")
            .unwrap();
        assert!(!reg.flags.contains(&"budget"));
    }
}
