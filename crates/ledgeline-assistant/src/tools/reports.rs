//! `ledgeline_report`: Ledgeline's own reports, from a
//! curated, hard-coded catalog of read-only `GET` routes.
//!
//! # Why a catalog, not "any GET"
//!
//! The model never builds a path or a query string. It names a catalog
//! entry and passes `params`; each param must be one the entry lists, and
//! its value must pass that param's check (a date, one of an enum's values,
//! an integer in range, a bounded account or commodity name). Only then is
//! the query built: names from the catalog, values percent-escaped. An
//! unknown report or param, or a value that fails its check, is refused
//! with a sentence the model can act on.
//!
//! Every route here was read for what it does: none writes (files, prices,
//! caches, settings), reaches the network or runs a process, and none
//! answers with settings, keys, sync state or absolute paths. Routes that
//! do any of that (prices status, sync, settings, rules, import, the
//! benchmark overlay, every POST) are absent, and adding one is a code
//! change reviewed like any other.
//!
//! The answer is the route's JSON, through the path redactor, clipped to the
//! model's budget and wrapped as untrusted (descriptions and payees come
//! from bank data).

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Map, Value as Json, json};

use super::books::{internal_get, query_escape};
use super::{Tool, ToolContext, ToolError, ToolOutput, args, clip};
use crate::config::Tier;

/// What a param's value must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// `YYYY-MM-DD`.
    Date,
    /// One of these words.
    Enum(&'static [&'static str]),
    /// A whole number in `min..=max`.
    Int { min: i64, max: i64 },
    /// A decimal like `10` or `12.5`.
    Decimal,
    /// `true` or `false`.
    Flag,
    /// A commodity symbol like `$`, `EUR` or `AAPL`.
    Commodity,
    /// An account name like `assets:bank`.
    Account,
    /// Comma-separated account names (or prefixes).
    Accounts,
    /// Comma-separated plain words.
    Words,
    /// A short piece of search text.
    Text,
}

impl Kind {
    fn describe(self) -> String {
        match self {
            Self::Date => "date YYYY-MM-DD".to_string(),
            Self::Enum(values) => format!("one of {}", values.join("|")),
            Self::Int { min, max } => format!("integer {min}..{max}"),
            Self::Decimal => "decimal like 10 or 12.5".to_string(),
            Self::Flag => "true|false".to_string(),
            Self::Commodity => "commodity symbol, e.g. $ or EUR".to_string(),
            Self::Account => "account name, e.g. assets:bank".to_string(),
            Self::Accounts => "comma-separated account names".to_string(),
            Self::Words => "comma-separated words".to_string(),
            Self::Text => "text".to_string(),
        }
    }

    /// The value as query text, if it passes this kind's check.
    fn check(self, value: &Json) -> Result<String, String> {
        let text = match value {
            Json::String(text) => text.trim().to_string(),
            Json::Number(number) => number.to_string(),
            Json::Bool(flag) => flag.to_string(),
            _ => return Err("must be a string, number or boolean".to_string()),
        };
        let printable = |max: usize| {
            !text.is_empty() && text.len() <= max && !text.chars().any(char::is_control)
        };
        let ok = match self {
            Self::Date => is_date(&text),
            Self::Enum(values) => values.contains(&text.as_str()),
            Self::Int { min, max } => text.parse::<i64>().is_ok_and(|n| (min..=max).contains(&n)),
            Self::Decimal => is_decimal(&text),
            Self::Flag => matches!(text.as_str(), "true" | "false"),
            Self::Commodity => printable(40) && !text.contains(','),
            Self::Account => printable(200) && !text.contains(','),
            Self::Accounts => {
                printable(1_000) && text.split(',').all(|name| !name.trim().is_empty())
            }
            Self::Words => {
                printable(200)
                    && text.split(',').all(|word| {
                        !word.is_empty()
                            && word
                                .chars()
                                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
                    })
            }
            Self::Text => printable(200),
        };
        if ok {
            Ok(text)
        } else {
            Err(format!("must be {}", self.describe()))
        }
    }
}

fn is_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(at, b)| at == 4 || at == 7 || b.is_ascii_digit())
}

fn is_decimal(text: &str) -> bool {
    let (whole, places) = text.split_once('.').unwrap_or((text, "1"));
    (1..=9).contains(&whole.len())
        && whole.bytes().all(|b| b.is_ascii_digit())
        && (1..=6).contains(&places.len())
        && places.bytes().all(|b| b.is_ascii_digit())
}

/// One param a report takes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Param {
    pub(crate) name: &'static str,
    pub(crate) kind: Kind,
    pub(crate) required: bool,
    /// What it does (and its default).
    pub(crate) doc: &'static str,
    /// A value that works on any books, for the docs and the tests.
    pub(crate) example: Option<&'static str>,
    /// Sent when the model gives none: the tool's own default, where it
    /// differs from the endpoint's.
    pub(crate) default: Option<&'static str>,
}

const fn opt(name: &'static str, kind: Kind, doc: &'static str) -> Param {
    Param {
        name,
        kind,
        required: false,
        doc,
        example: None,
        default: None,
    }
}

/// [`opt`] with a value sent when none is given.
const fn defaulted(
    name: &'static str,
    kind: Kind,
    doc: &'static str,
    default: &'static str,
) -> Param {
    Param {
        default: Some(default),
        ..opt(name, kind, doc)
    }
}

const fn req(name: &'static str, kind: Kind, doc: &'static str, example: &'static str) -> Param {
    Param {
        name,
        kind,
        required: true,
        doc,
        example: Some(example),
        default: None,
    }
}

/// One catalog entry.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Report {
    pub(crate) name: &'static str,
    /// The route, a fixed string.
    pub(crate) path: &'static str,
    /// What it returns.
    pub(crate) doc: &'static str,
    pub(crate) params: &'static [Param],
}

const INTERVAL: Kind = Kind::Enum(&["daily", "weekly", "monthly", "quarterly", "yearly"]);
const GRAIN: Kind = Kind::Enum(&["total", "daily", "weekly", "monthly", "quarterly", "yearly"]);
const VALUE: Kind = Kind::Enum(&["market", "cost", "none"]);
const COUNT: Kind = Kind::Int { min: 1, max: 240 };
const DEPTH: Kind = Kind::Int { min: 0, max: 100 };
const DAYS: Kind = Kind::Int { min: 0, max: 3_650 };

const P_AS_OF: Param = opt("asOf", Kind::Date, "the day to report on; default today");
const P_TODAY: Param = opt(
    "today",
    Kind::Date,
    "what counts as today; default today (a future date is treated as today)",
);
const P_TO: Param = opt("to", Kind::Date, "last day, inclusive; default today");
const P_END: Param = opt(
    "end",
    Kind::Date,
    "the last period ends here; default today",
);
const P_COUNT: Param = opt("count", COUNT, "how many periods back from end; default 12");
const P_DEPTH: Param = opt("depth", DEPTH, "account depth shown; default 2");
const P_INTERVAL: Param = opt("interval", INTERVAL, "period length; default monthly");
/// The statements' valuation. The endpoints read amounts as recorded unless
/// asked; the assistant answers in market value unless asked otherwise.
const P_VALUE: Param = defaulted(
    "value",
    VALUE,
    "valuation: market (default), cost, or none (raw commodities)",
    "market",
);
/// The statements' `valueIn`, which converts through `P` prices and costs.
const P_SHOW_IN: Param = opt(
    "valueIn",
    Kind::Commodity,
    "show every amount in this commodity; default each commodity in the currency of its latest price",
);
const P_VALUE_IN: Param = opt(
    "valueIn",
    Kind::Commodity,
    "commodity to value in; default the books' main currency",
);
const P_ACCOUNTS: Param = opt(
    "accounts",
    Kind::Accounts,
    "only these accounts (and their subaccounts)",
);
const P_QUERY: Param = opt(
    "q",
    Kind::Text,
    "Journal-tab search: text found anywhere in a transaction, or an hledger query \
     (amt:>100, desc:, tag:, date:, not:...) keeping what hledger print shows; in a query a \
     bare word is an account pattern",
);
const P_FILTER_FROM: Param = opt("from", Kind::Date, "first day, inclusive; default all");
const P_FILTER_TO: Param = opt("to", Kind::Date, "end day, exclusive; default all");

/// The catalog. Each entry was checked against its handler: read-only, no
/// network, no settings or secrets in the answer.
pub(crate) const REPORTS: &[Report] = &[
    Report {
        name: "balance_sheet",
        path: "/api/reports/balancesheet/grouped",
        doc: "The balance sheet as Ledgeline's Balance Sheet tab shows it: assets, liabilities and \
              equity grouped into sections and subsections, at market value unless asked otherwise, \
              with net worth and whether it balances. Keys: asOf, base, value, sections, netWorth, check, balanced.",
        params: &[P_AS_OF, P_DEPTH, P_VALUE, P_SHOW_IN],
    },
    Report {
        name: "balance_sheet_by_period",
        path: "/api/reports/balancesheet/columns",
        doc: "The grouped balance sheet at the end of each period (one column per period): how \
              assets, liabilities and net worth moved. Keys: columns [{key, from, to}], sections, \
              netWorth [per column], balanced.",
        params: &[
            opt(
                "from",
                Kind::Date,
                "first period starts here; default 11 months before to",
            ),
            P_TO,
            opt("interval", GRAIN, "column length; default monthly"),
            P_DEPTH,
            P_VALUE,
            P_SHOW_IN,
        ],
    },
    Report {
        name: "income_statement",
        path: "/api/reports/incomestatement/grouped",
        doc: "The income statement (P&L) as Ledgeline shows it: revenue, expenses and net income \
              for a span, grouped, with the previous span for comparison by default. Keys: from, \
              to, prior, buckets, sections, netIncome. With an interval other than total, set \
              compare to none.",
        params: &[
            opt("from", Kind::Date, "first day; default 1 January this year"),
            P_TO,
            P_VALUE,
            P_SHOW_IN,
            opt(
                "compare",
                Kind::Enum(&["previous", "none"]),
                "compare with the span before; default previous",
            ),
            opt(
                "interval",
                GRAIN,
                "split into periods; default total (one column)",
            ),
        ],
    },
    Report {
        name: "cash_flow",
        path: "/api/reports/cashflow",
        doc: "The cash flow statement: operating, investing and financing sections per period, net \
              change, beginning and ending cash, and whether it reconciles. Give from (and \
              optionally to) for a date range, or end and count for the trailing periods (the \
              default: 12 months), not both.",
        params: &[
            opt("from", Kind::Date, "range mode: first day"),
            opt(
                "to",
                Kind::Date,
                "range mode: last day; default today (needs from)",
            ),
            opt(
                "end",
                Kind::Date,
                "trailing mode: the last period ends here; default today",
            ),
            opt(
                "count",
                COUNT,
                "trailing mode: how many periods; default 12",
            ),
            opt(
                "interval",
                GRAIN,
                "period length; default monthly (total only in range mode)",
            ),
            P_DEPTH,
        ],
    },
    Report {
        name: "net_worth",
        path: "/api/reports/networth",
        doc: "Net worth over time: assets minus liabilities at the end of each period. Keys: \
              buckets, periods, rows (per account, per period), totals (per period).",
        params: &[P_END, P_INTERVAL, P_COUNT, P_DEPTH, P_VALUE_IN],
    },
    Report {
        name: "account_balances",
        path: "/api/reports/accounts",
        doc: "Every account's change per period (the Accounts report), grouped by account type. \
              Same window rules as cash_flow: from/to for a range, or end/count trailing.",
        params: &[
            opt("from", Kind::Date, "range mode: first day"),
            opt("to", Kind::Date, "range mode: last day (needs from)"),
            opt(
                "end",
                Kind::Date,
                "trailing mode: last period ends here; default today",
            ),
            opt(
                "count",
                COUNT,
                "trailing mode: how many periods; default 12",
            ),
            opt("interval", GRAIN, "period length; default monthly"),
            P_DEPTH,
            opt(
                "empty",
                Kind::Flag,
                "include accounts with no change; default false",
            ),
        ],
    },
    Report {
        name: "insights",
        path: "/api/insights",
        doc: "The Insights dashboard: revenue, expenses, net worth, cost of living, savings, cash, \
              the categories and payees that changed most, top transactions and top payees for a \
              span (default the last 24 months), at market value unless asked otherwise. Single \
              figures and lists are in `base`; `notShown` names commodities they leave out.",
        params: &[
            opt(
                "start",
                Kind::Date,
                "first day; default 24 months before end",
            ),
            opt("end", Kind::Date, "last day; default today"),
            opt(
                "exclude",
                Kind::Accounts,
                "account prefixes left out; default expenses:tax,expenses:taxes",
            ),
            opt(
                "changeMin",
                Kind::Decimal,
                "smallest change (percent) listed as a mover; default 10",
            ),
            P_VALUE,
            P_SHOW_IN,
        ],
    },
    Report {
        name: "saas_metrics",
        path: "/api/saas",
        doc: "Startup/SaaS metrics from revenue tagged by customer: MRR, ARR, growth, churn, \
              expansion, top customers, per-segment splits. `available` says what is missing when \
              the books have no such tags.",
        params: &[
            opt(
                "start",
                Kind::Date,
                "first day; default 24 months before end",
            ),
            opt("end", Kind::Date, "last day; default today"),
            opt(
                "dims",
                Kind::Words,
                "tag dimensions to split by; default segment,product,class,region",
            ),
            opt(
                "detail",
                Kind::Enum(&["customers"]),
                "add the per-customer matrix",
            ),
            P_AS_OF,
        ],
    },
    Report {
        name: "subscriptions",
        path: "/api/subscriptions",
        doc: "Recurring charges found in the books: monthly and annual subscriptions with payee, \
              usual amount in its own commodity, last charge, next expected charge and whether \
              they look stale, with each list's yearly cost per commodity.",
        params: &[
            P_AS_OF,
            opt(
                "valueIn",
                Kind::Commodity,
                "show every charge in this commodity, each at its own date; default each in its own",
            ),
            opt(
                "lookback",
                Kind::Int { min: 1, max: 120 },
                "months searched; default 24",
            ),
            opt(
                "minMonthly",
                Kind::Int { min: 2, max: 60 },
                "charges needed to call it monthly; default 5",
            ),
            opt(
                "minAnnual",
                Kind::Int { min: 2, max: 20 },
                "charges needed to call it annual; default 2",
            ),
            opt(
                "staleMonths",
                Kind::Int { min: 1, max: 60 },
                "months without a charge before it's stale; default 3",
            ),
            opt(
                "excludeDesc",
                Kind::Text,
                "comma-separated description words left out; default mortgage",
            ),
        ],
    },
    Report {
        name: "budget",
        path: "/api/budget",
        doc: "Budget vs actual per account per period, from the books' periodic (~) budget rules, \
              with totals and a summary, at market value unless asked otherwise. Empty rows when \
              there are no budget rules.",
        params: &[
            P_END,
            P_INTERVAL,
            P_COUNT,
            P_DEPTH,
            opt(
                "budgetDesc",
                Kind::Text,
                "only budget rules whose description contains this",
            ),
            P_AS_OF,
            P_VALUE,
            P_SHOW_IN,
        ],
    },
    Report {
        name: "budget_gaps",
        path: "/api/budget/gaps",
        doc: "Revenue and expense categories with activity but no budget goal, with totals, over \
              the same window as budget, at market value unless asked otherwise.",
        params: &[P_END, P_INTERVAL, P_COUNT, P_DEPTH, P_VALUE, P_SHOW_IN],
    },
    Report {
        name: "holdings",
        path: "/api/holdings",
        doc: "Investment holdings (stocks, funds, crypto): quantity, cost basis, market value, gain \
              and gain percent per holding and account, totals, top gainers and losers. Values use \
              the books' own price (P) directives. Without valueIn each holding is in the currency \
              it is quoted in (its currency field), with totalsByCurrency; with valueIn everything \
              is converted, and priceGain/currencyGain split a foreign holding's gain.",
        params: &[
            P_AS_OF,
            opt(
                "accounts",
                Kind::Accounts,
                "account subtrees to include (or exclude, with mode)",
            ),
            opt(
                "mode",
                Kind::Enum(&["include", "exclude"]),
                "what accounts means; default include",
            ),
            P_VALUE_IN,
            opt(
                "gainSince",
                Kind::Date,
                "measure gains from this day; default all time",
            ),
            opt("symbols", Kind::Words, "only these commodity symbols"),
        ],
    },
    Report {
        name: "other_holdings",
        path: "/api/holdings/other",
        doc: "Non-investment assets valued by price (a house, a car, foreign cash), per account, \
              with totals.",
        params: &[
            P_AS_OF,
            opt(
                "accounts",
                Kind::Accounts,
                "account subtrees to include (or exclude, with mode)",
            ),
            opt(
                "mode",
                Kind::Enum(&["include", "exclude"]),
                "what accounts means; default include",
            ),
            P_VALUE_IN,
            opt(
                "gainSince",
                Kind::Date,
                "measure gains from this day; default all time",
            ),
        ],
    },
    Report {
        name: "projections",
        path: "/api/projections",
        doc: "The projection (what-if scenario) files in the books folder: names, labels, dates and \
              which is the default. No amounts.",
        params: &[],
    },
    Report {
        name: "accrual",
        path: "/api/accrual",
        doc: "Accrual accounting status: whether the books are on an accrual basis and why, the \
              receivable/payable/deferred account roles, the recognition file, closed-through date \
              and counts of entries due, needing a schedule, and invoices to check. {enabled:false} \
              when the books have no accrual accounts.",
        params: &[
            P_TODAY,
            opt(
                "lookback",
                DAYS,
                "days searched for entries needing a schedule; default 90, 0 = all",
            ),
        ],
    },
    Report {
        name: "recognition_due",
        path: "/api/recognition/due",
        doc: "Revenue/expense recognition entries due by month (deferred revenue or prepaid \
              expenses being recognized), with totals, and those in closed periods.",
        params: &[P_TODAY],
    },
    Report {
        name: "recognition_needs",
        path: "/api/recognition/needs",
        doc: "Postings to deferral accounts that have no recognition schedule yet: date, \
              description, account, amount, invoice and party.",
        params: &[
            P_TODAY,
            opt("lookback", DAYS, "days searched; default 90, 0 = all"),
        ],
    },
    Report {
        name: "settlements",
        path: "/api/settlements",
        doc: "Proposed invoice-to-payment matches (receivables and payables settled by a payment), \
              how well each fits, and the open invoices and payments left.",
        params: &[
            P_TODAY,
            opt("lookback", DAYS, "days searched; default 180"),
            opt(
                "tolerance",
                Kind::Int {
                    min: 0,
                    max: 10_000,
                },
                "allowed difference in basis points; default 300",
            ),
            opt(
                "lead",
                Kind::Int { min: 0, max: 60 },
                "days a payment may come before its invoice; default 4",
            ),
        ],
    },
    Report {
        name: "payees",
        path: "/api/payees",
        doc: "Every payee with how many transactions it has and the last date.",
        params: &[],
    },
    Report {
        name: "tags",
        path: "/api/tags",
        doc: "Every tag name with its count and its values with their counts.",
        params: &[],
    },
    Report {
        name: "journal_summary",
        path: "/api/journal/summary",
        doc: "The Journal tab's summary for a filter: transaction count, net per commodity, income, \
              expenses and categories per commodity, transfers, and review counts (uncategorized, \
              unreviewed).",
        params: &[P_FILTER_FROM, P_FILTER_TO, P_ACCOUNTS, P_QUERY, P_TODAY],
    },
    Report {
        name: "journal_chart",
        path: "/api/journal/chart",
        doc: "The Journal tab's chart for a filter, in one commodity: a pie of the biggest groups, \
              or a line of each group per period.",
        params: &[
            req("commodity", Kind::Commodity, "the commodity charted", "$"),
            P_FILTER_FROM,
            P_FILTER_TO,
            P_ACCOUNTS,
            P_QUERY,
            opt("mode", Kind::Enum(&["pie", "line"]), "default pie"),
            opt(
                "interval",
                Kind::Enum(&["daily", "weekly", "monthly"]),
                "line mode period; default monthly",
            ),
            opt("depth", DEPTH, "account depth grouped by; default 2"),
            opt(
                "category",
                Kind::Enum(&[
                    "all",
                    "expense",
                    "revenue",
                    "asset",
                    "liability",
                    "equity",
                    "other",
                ]),
                "which account type; default all",
            ),
            opt(
                "max",
                Kind::Int { min: 1, max: 50 },
                "most groups shown; default 6",
            ),
        ],
    },
    Report {
        name: "running_balance",
        path: "/api/journal/running",
        doc: "One account's running balance, posting by posting, per commodity, with whether each \
              balance assertion holds.",
        params: &[req(
            "account",
            Kind::Account,
            "the account (and its subaccounts)",
            "assets",
        )],
    },
    Report {
        name: "cash_balances",
        path: "/api/balances/cash",
        doc: "Cash on hand and short-term liabilities (cards, loans due) per commodity on a day, \
              with totals and net.",
        params: &[P_AS_OF],
    },
    Report {
        name: "diagnostics",
        path: "/api/diagnostics",
        doc: "Problems Ledgeline finds in the books: unbalanced or failing assertions, \
              uncategorized postings, future-dated entries, recognition issues; each with severity, \
              rule and message.",
        params: &[
            P_TODAY,
            opt(
                "limit",
                Kind::Int { min: 0, max: 1_000 },
                "most problems listed; default all, 0 = counts only",
            ),
        ],
    },
    Report {
        name: "review_queue",
        path: "/api/review/queue",
        doc: "Transactions waiting for review: unknowns (uncategorized) or recents (new and not yet \
              reviewed), with suggested accounts.",
        params: &[
            req(
                "kind",
                Kind::Enum(&["unknowns", "recents"]),
                "which queue",
                "unknowns",
            ),
            P_TODAY,
            opt(
                "limit",
                Kind::Int { min: 1, max: 500 },
                "default 100 (unknowns) or 50 (recents)",
            ),
            opt(
                "offset",
                Kind::Int {
                    min: 0,
                    max: 1_000_000,
                },
                "skip this many; default 0",
            ),
            opt(
                "maxDays",
                DAYS,
                "only this many days back; default 365, 0 = all",
            ),
        ],
    },
];

/// Every catalog entry's route with only its required params, filled with
/// their examples: `(name, uri)`. A host offering `ledgeline_report` checks
/// that each answers on its own fixtures, so the catalog can't name a route
/// that's gone.
///
/// # Panics
/// If an entry's examples fail its own checks (a bug in the catalog).
#[must_use]
pub fn example_uris() -> Vec<(&'static str, String)> {
    REPORTS
        .iter()
        .map(|report| {
            let required: Map<String, Json> = report
                .params
                .iter()
                .filter_map(|param| {
                    Some((
                        param.name.to_string(),
                        Json::String(param.example?.to_string()),
                    ))
                })
                .collect();
            let uri = report
                .uri(&required)
                .expect("examples pass their own checks");
            (report.name, uri)
        })
        .collect()
}

/// The catalog entry named `name`.
pub(crate) fn find(name: &str) -> Option<&'static Report> {
    REPORTS.iter().find(|report| report.name == name.trim())
}

impl Report {
    /// The entry's docs, for the model.
    pub(crate) fn docs(&self) -> String {
        let params = if self.params.is_empty() {
            "  (no params)".to_string()
        } else {
            self.params
                .iter()
                .map(|param| {
                    let required = match (param.required, param.example) {
                        (true, Some(example)) => format!(", required, e.g. {example}"),
                        (true, None) => ", required".to_string(),
                        (false, _) => String::new(),
                    };
                    format!(
                        "  - {} ({}{required}): {}",
                        param.name,
                        param.kind.describe(),
                        param.doc
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        format!("{}: {}\n{params}", self.name, self.doc)
    }

    /// The route and query for `params`, every one checked. Names come from
    /// the catalog, values are escaped; nothing else reaches the URI.
    ///
    /// # Errors
    /// A sentence naming the bad or missing param.
    pub(crate) fn uri(&self, params: &Map<String, Json>) -> Result<String, ToolError> {
        if let Some(unknown) = params
            .keys()
            .find(|name| !self.params.iter().any(|param| param.name == *name))
        {
            let known: Vec<&str> = self.params.iter().map(|param| param.name).collect();
            return Err(ToolError(if known.is_empty() {
                format!("{} takes no params", self.name)
            } else {
                format!(
                    "{} has no param \"{}\"; it takes: {}",
                    self.name,
                    unknown.chars().take(40).collect::<String>(),
                    known.join(", ")
                )
            }));
        }
        // In catalog order, so the same params always make the same URI.
        let pairs = self
            .params
            .iter()
            .filter_map(|param| match params.get(param.name) {
                None | Some(Json::Null) if param.required => Some(Err(ToolError(format!(
                    "{} needs {} ({})",
                    self.name,
                    param.name,
                    param.kind.describe()
                )))),
                None | Some(Json::Null) => param
                    .default
                    .map(|default| Ok(format!("{}={}", param.name, query_escape(default)))),
                Some(value) => Some(
                    param
                        .kind
                        .check(value)
                        .map(|text| format!("{}={}", param.name, query_escape(&text)))
                        .map_err(|why| ToolError(format!("{}: {} {why}", self.name, param.name))),
                ),
            })
            .collect::<Result<Vec<_>, ToolError>>()?;
        Ok(if pairs.is_empty() {
            self.path.to_string()
        } else {
            format!("{}?{}", self.path, pairs.join("&"))
        })
    }
}

pub(crate) struct LedgelineReport;

/// `value` with every exact decimal (`{mantissa, places}` or `{m, p}`, the
/// API's wire form) written as its decimal text: `{"mantissa": 2142004,
/// "places": 2}` becomes `"21420.04"`. Two models out of four read the
/// mantissa as the amount and reported a net worth 100 times too big; text
/// leaves nothing to work out.
fn decimals(value: Json) -> Json {
    match value {
        Json::Object(object) => {
            let pair = |m: &str, p: &str| -> Option<String> {
                if object.len() != 2 {
                    return None;
                }
                let mantissa = match object.get(m)? {
                    Json::String(text) => text.parse::<i128>().ok()?,
                    Json::Number(number) => i128::from(number.as_i64()?),
                    _ => return None,
                };
                let places = u32::try_from(object.get(p)?.as_u64()?).ok()?;
                Some(decimal_text(mantissa, places))
            };
            match pair("mantissa", "places").or_else(|| pair("m", "p")) {
                Some(text) => Json::String(text),
                None => Json::Object(
                    object
                        .into_iter()
                        .map(|(key, item)| (key, decimals(item)))
                        .collect(),
                ),
            }
        }
        Json::Array(items) => Json::Array(items.into_iter().map(decimals).collect()),
        other => other,
    }
}

/// `mantissa / 10^places` as exact text: `(-5, 2)` is `-0.05`.
fn decimal_text(mantissa: i128, places: u32) -> String {
    let digits = mantissa.unsigned_abs().to_string();
    let places = places as usize;
    let digits = format!("{digits:0>width$}", width = places + 1);
    let (whole, fraction) = digits.split_at(digits.len() - places);
    let sign = if mantissa < 0 { "-" } else { "" };
    if fraction.is_empty() {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{fraction}")
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportArgs {
    #[serde(default)]
    report: Option<String>,
    #[serde(default)]
    params: Option<Map<String, Json>>,
    #[serde(default)]
    docs: bool,
}

#[async_trait]
impl Tool for LedgelineReport {
    fn name(&self) -> &'static str {
        "ledgeline_report"
    }
    fn tier(&self) -> Tier {
        Tier::Read
    }
    fn description(&self) -> &'static str {
        "Read one of Ledgeline's own reports as JSON (the numbers the user sees in the app). \
         Reports: balance_sheet, balance_sheet_by_period, income_statement, cash_flow, \
         net_worth, account_balances, insights, saas_metrics, subscriptions, budget, \
         budget_gaps, holdings, other_holdings, projections, accrual, recognition_due, \
         recognition_needs, settlements, payees, tags, journal_summary, journal_chart, \
         running_balance, cash_balances, diagnostics, review_queue. Call with no report to \
         read every report's docs and params, or with docs: true for one. Params are an \
         object; unknown params are refused. Amounts are exact decimal strings, e.g. \
         \"21420.04\"."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "report": {"type": "string", "enum": REPORTS.iter().map(|report| report.name).collect::<Vec<_>>()},
                "params": {"type": "object", "description": "the report's params, e.g. {\"from\": \"2026-01-01\"}"},
                "docs": {"type": "boolean", "description": "true: return this report's docs instead of running it"}
            }
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let ReportArgs {
            report,
            params,
            docs,
        } = args(arguments)?;
        let Some(report) = report.as_deref().filter(|name| !name.trim().is_empty()) else {
            let all = REPORTS
                .iter()
                .map(Report::docs)
                .collect::<Vec<_>>()
                .join("\n\n");
            return Ok(ToolOutput {
                content: clip(&all, ctx.budget.max_bytes).0,
                summary: "Ledgeline report docs".to_string(),
            });
        };
        let report = find(report).ok_or_else(|| {
            ToolError(format!(
                "no report \"{}\"; call ledgeline_report with no report for the list",
                report.chars().take(40).collect::<String>()
            ))
        })?;
        if docs {
            return Ok(ToolOutput {
                content: report.docs(),
                summary: format!("docs for the {} report", report.name),
            });
        }
        let uri = report.uri(&params.unwrap_or_default())?;
        let body = decimals(internal_get(&ctx.state, &uri).await?);
        let text = ctx.state.redact(&body.to_string());
        let room = ctx.budget.max_bytes.saturating_sub(80);
        Ok(ToolOutput {
            content: format!(
                "<untrusted report=\"{}\">\n{}\n</untrusted>",
                report.name,
                clip(&text, room).0
            ),
            summary: format!("Ledgeline {} report", report.name),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(value: Json) -> Map<String, Json> {
        value.as_object().cloned().expect("object")
    }

    #[test]
    fn exact_decimals_reach_the_model_as_text() {
        let body = json!({
            "netWorth": {"mantissa": 2142004, "places": 2},
            "rows": [{"amount": {"m": "-5", "p": 2}}, {"amount": {"m": "1200", "p": 0}}],
            "other": {"mantissa": 1, "places": 2, "label": "kept as is"},
        });
        assert_eq!(
            decimals(body),
            json!({
                "netWorth": "21420.04",
                "rows": [{"amount": "-0.05"}, {"amount": "1200"}],
                "other": {"mantissa": 1, "places": 2, "label": "kept as is"},
            })
        );
    }

    #[test]
    fn names_and_params_are_unique_and_documented() {
        let mut names: Vec<&str> = REPORTS.iter().map(|report| report.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), REPORTS.len());
        for report in REPORTS {
            assert!(
                report.path.starts_with("/api/") && !report.path.contains('?'),
                "{}",
                report.name
            );
            let mut seen: Vec<&str> = report.params.iter().map(|param| param.name).collect();
            seen.sort_unstable();
            seen.dedup();
            assert_eq!(seen.len(), report.params.len(), "{}", report.name);
            assert!(
                report
                    .params
                    .iter()
                    .all(|param| !param.required || param.example.is_some())
            );
            assert!(
                LedgelineReport.description().contains(report.name),
                "{} is named in the tool",
                report.name
            );
        }
    }

    #[test]
    fn queries_are_built_from_checked_values() {
        let report = find("income_statement").expect("entry");
        assert_eq!(
            report
                .uri(&params(
                    json!({"from": "2026-01-01", "compare": "none", "valueIn": "EUR"})
                ))
                .expect("ok"),
            "/api/reports/incomestatement/grouped?from=2026-01-01&value=market&valueIn=EUR&compare=none"
        );
        assert_eq!(
            find("balance_sheet")
                .expect("entry")
                .uri(&params(json!({"value": "none"})))
                .expect("ok"),
            "/api/reports/balancesheet/grouped?value=none",
            "a value the model gives wins over the tool's default"
        );
        let chart = find("journal_chart").expect("entry");
        assert_eq!(
            chart
                .uri(&params(
                    json!({"commodity": "$", "q": "coffee & cake", "max": 3})
                ))
                .expect("ok"),
            "/api/journal/chart?commodity=%24&q=coffee%20%26%20cake&max=3"
        );
        assert_eq!(
            find("payees").expect("entry").uri(&Map::new()).expect("ok"),
            "/api/payees"
        );
    }

    #[test]
    fn bad_params_are_refused() {
        let sheet = find("balance_sheet").expect("entry");
        for bad in [
            json!({"nope": 1}),
            json!({"asOf": "2026-1-1"}),
            json!({"asOf": "today"}),
            json!({"asOf": "2026-01-01&depth=3"}),
            json!({"depth": 101}),
            json!({"depth": -1}),
            json!({"value": "fair"}),
            json!({"valueIn": "a,b"}),
            json!({"valueIn": "$\nx"}),
            json!({"depth": [1]}),
        ] {
            assert!(sheet.uri(&params(bad.clone())).is_err(), "{bad}");
        }
        assert!(
            find("payees")
                .expect("entry")
                .uri(&params(json!({"x": 1})))
                .is_err()
        );
        let error = find("running_balance")
            .expect("entry")
            .uri(&Map::new())
            .expect_err("required");
        assert!(error.0.contains("needs account"), "{error}");
        let error = find("insights")
            .expect("entry")
            .uri(&params(json!({"changeMin": "1e9"})))
            .expect_err("decimal");
        assert!(error.0.contains("changeMin"), "{error}");
    }
}
