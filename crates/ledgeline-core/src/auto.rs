//! Applying `= QUERY` auto-posting rules to a transaction, as
//! `hledger print --auto` does.
//!
//! # hledger 1.52's behaviour, which this reproduces
//!
//! Verified by scratch journals:
//!
//! - Rules apply in file order. Each one walks the transaction's postings AS
//!   THE EARLIER RULES LEFT THEM, so a later rule matches an earlier rule's
//!   generated postings; a rule never matches its own.
//! - Wherever the query matches a posting, the rule's postings are inserted
//!   immediately below it. A transaction-level term (`desc:`) matches every
//!   posting, so the rule fires once per posting.
//! - `*N` multiplies the matched amount exactly — `$333.33 * 0.1` is
//!   `$33.333` — and a TOTAL cost (`@@`) with it; a unit cost is unchanged.
//!   Of a posting in several commodities, only the amounts the query's
//!   `cur:` and `amt:` terms admit are multiplied (`= assets cur:USD` with
//!   `*1` on `10 EUR + 10 USD` writes `10 USD`); when none is, the generated
//!   posting is amountless zero. Checked on hledger 2.0.99, 2026-12-19.
//!   `*N CUR` also re-denominates, and takes the cost written after it (`*2
//!   EUR @ $3`), or none, in place of the matched one. A bare `N` is written as is, with no
//!   commodity — the manual says it takes the matched one, the binary does
//!   not (verified), and this follows the binary.
//! - One amountless posting balances the rule's other generated postings of
//!   its own group, AT COST: the regular ones, or the balanced-virtual ones. An
//!   amountless `(virtual)` posting has nothing to balance and is zero.
//! - `%account` in an account name is the matched posting's account.
//! - A generated posting carries the matched posting's dates and the tags
//!   `generated-posting` / `_generated-posting` (value `= QUERY`); a
//!   transaction a rule touched carries `modified-transaction` /
//!   `_modified-transaction`.
//!
//! A rule whose query is unsupported never fires ([`crate::query`]), nor does
//! one with a balance assignment (`assets:cash  = $5`): hledger reads it, and
//! refuses the journal under `--auto` when it matches a transaction.

use crate::assignments::AUTO_POSTED_ASSIGNMENT;
use crate::decimal::{Dec, DecError};
use crate::model::{
    AccountName, Amount, AmountStyle, AutoAmount, AutoPosting, AutoPostingRule, Commodity,
    CostKind, FindingKind, Generated, Journal, ParseFinding, Posting, PostingType, RuleRef,
    Transaction,
};
use crate::query::Query;
use std::collections::BTreeMap;
use std::sync::Arc;

/// The tag a generated posting carries, valued `= QUERY` (hledger's own).
pub const GENERATED_POSTING_TAG: &str = "generated-posting";
/// Its hidden twin.
pub const HIDDEN_GENERATED_POSTING_TAG: &str = "_generated-posting";
/// The tag a transaction a rule changed carries.
pub const MODIFIED_TRANSACTION_TAG: &str = "modified-transaction";
/// Its hidden twin.
pub const HIDDEN_MODIFIED_TRANSACTION_TAG: &str = "_modified-transaction";

/// `txn` with every rule in `rules` applied, in order. Unchanged (and not
/// tagged) when no rule matched.
///
/// # Errors
/// [`DecError`] when a multiplication or an inferred sum overflows.
pub fn apply(rules: &[AutoPostingRule], txn: &Transaction) -> Result<Transaction, DecError> {
    apply_counted(rules, txn).map(|(txn, _)| txn)
}

/// [`apply`], and how many times each rule fired on `txn` (one count per rule,
/// in order) — what [`refused_amountless`] needs. A rule with a balance
/// assignment is counted where it matches, though it adds nothing.
///
/// # Errors
/// As [`apply`].
pub fn apply_counted(
    rules: &[AutoPostingRule],
    txn: &Transaction,
) -> Result<(Transaction, Vec<usize>), DecError> {
    apply_counted_with(rules, txn, &|_| Vec::new())
}

/// [`apply_counted`], a `tag:` term also seeing the tags each posting
/// inherits from its account's declaration (and its ancestors') — as hledger
/// 1.52 matches them (`= tag:taxable` fires on `expenses:food:lunch` under
/// `account expenses:food ; taxable:yes`; a COMMODITY directive's tags do not
/// reach a rule, verified 2026-10-28).
pub(crate) fn apply_counted_with(
    rules: &[AutoPostingRule],
    txn: &Transaction,
    inherited: &dyn Fn(&Posting) -> Vec<(String, String)>,
) -> Result<(Transaction, Vec<usize>), DecError> {
    let mut postings = txn.postings.clone();
    let mut fired = vec![0; rules.len()];
    for (index, rule) in rules.iter().enumerate() {
        // A rule that matches nothing here (the common case, over a whole
        // journal) costs one scan and no copy.
        // A posting lot tracking generated did not exist when hledger ran the
        // rules (it adds auto postings first), so no rule sees it.
        // `any:` and `all:` read a posting's siblings: the transaction as the
        // rules before this one left it, as hledger hands each rule.
        let view = rule.query.reads_siblings().then(|| Transaction {
            postings: postings.clone(),
            ..txn.clone()
        });
        let (seen, candidates) = view.as_ref().map_or((txn, postings.as_slice()), |view| {
            (view, view.postings.as_slice())
        });
        let matches = |posting: &Posting| {
            !matches!(posting.generated.as_deref(), Some(Generated::Lots))
                && rule.query.matches(seen, posting, inherited)
        };
        if rule.query.unsupported().is_some() || !candidates.iter().any(matches) {
            continue;
        }
        if rule.assigns_a_balance() {
            fired[index] = candidates.iter().filter(|posting| matches(posting)).count();
            continue;
        }
        let mut out = Vec::with_capacity(postings.len());
        for posting in candidates {
            out.push(posting.clone());
            if matches(posting) {
                out.extend(generate(rule, index, posting)?);
                fired[index] += 1;
            }
        }
        postings = out;
    }
    if fired
        .iter()
        .zip(rules)
        .all(|(count, rule)| *count == 0 || rule.assigns_a_balance())
    {
        return Ok((txn.clone(), fired));
    }
    let mut tags = txn.tags.clone();
    for name in [MODIFIED_TRANSACTION_TAG, HIDDEN_MODIFIED_TRANSACTION_TAG] {
        if !tags.iter().any(|(tag, _)| tag == name) {
            tags.push((name.to_string(), String::new()));
        }
    }
    Ok((
        Transaction {
            postings,
            tags,
            ..txn.clone()
        },
        fired,
    ))
}

/// `journal` with its own `=` rules applied to every transaction — what
/// `hledger --auto` reads. Rules come from the whole
/// journal, `include`d files too, in file order; periodic (`~`) rules are
/// untouched, so a budget's goals never gain auto postings while its actuals
/// do (`bal --budget --auto`, verified 2026-10-28).
///
/// Each generated posting carries [`Posting::generated`] naming its rule's
/// position in `journal.auto_rules`. A transaction whose arithmetic overflows
/// keeps its own postings; nothing realistic reaches that. One matched by a
/// rule with a balance assignment gets a [`FindingKind::AutoRule`] finding, as
/// hledger refuses the journal there.
#[must_use]
pub fn apply_journal(journal: &Journal) -> Journal {
    // Destructured so a new `Journal` field is a compile error here rather
    // than a silently dropped one.
    let Journal {
        source_name,
        source_files,
        data_files,
        transactions,
        time_transactions,
        periodic_transactions,
        auto_rules,
        accounts,
        aliases,
        commodity_styles,
        commodity_tags,
        commodity_aliases,
        declared_commodities,
        assert_rules,
        findings,
        prices,
        default_commodity,
        decimal_mark,
        leading_comment,
        joined_types,
    } = journal;
    let account_tags = crate::wire::account_tag_map(accounts);
    let inherited =
        |posting: &Posting| crate::wire::inherited_account_tags(&posting.account, &account_tags);
    let mut refused: Vec<(usize, usize)> = Vec::new();
    let transactions = transactions
        .iter()
        .enumerate()
        .map(|(position, txn)| {
            // Idempotent: a journal handed back in after an earlier
            // application has its generated postings dropped first, so a rule
            // never fires on its own output a second time.
            // A rule's output only: lot tracking's generated legs stay.
            let by_rule = |posting: &Posting| {
                posting
                    .generated
                    .as_deref()
                    .is_some_and(|g| g.rule().is_some())
            };
            let written;
            let txn = if txn.postings.iter().any(by_rule) {
                written = Transaction {
                    postings: txn
                        .postings
                        .iter()
                        .filter(|posting| !by_rule(posting))
                        .cloned()
                        .collect(),
                    ..txn.clone()
                };
                &written
            } else {
                txn
            };
            let Ok((applied, fired)) = apply_counted_with(auto_rules, txn, &inherited) else {
                return txn.clone();
            };
            refused.extend(
                fired
                    .iter()
                    .zip(auto_rules)
                    .enumerate()
                    .filter(|(_, (count, rule))| **count > 0 && rule.assigns_a_balance())
                    .map(|(rule, _)| (rule, position)),
            );
            applied
        })
        .collect();
    let findings = findings
        .iter()
        .filter(|finding| finding.kind != FindingKind::AutoRule)
        .cloned()
        .chain(refused.into_iter().map(|(rule, position)| {
            let rule = &auto_rules[rule];
            ParseFinding {
                kind: FindingKind::AutoRule,
                source_file: rule.source_file.clone(),
                line: rule.source_span.0.line,
                transaction: Some(position),
                account: None,
                message: AUTO_POSTED_ASSIGNMENT.to_string(),
            }
        }))
        .collect();
    Journal {
        source_name: source_name.clone(),
        source_files: source_files.clone(),
        data_files: data_files.clone(),
        transactions,
        time_transactions: time_transactions.clone(),
        periodic_transactions: periodic_transactions.clone(),
        auto_rules: auto_rules.clone(),
        accounts: accounts.clone(),
        aliases: aliases.clone(),
        commodity_styles: commodity_styles.clone(),
        commodity_tags: commodity_tags.clone(),
        commodity_aliases: commodity_aliases.clone(),
        declared_commodities: declared_commodities.clone(),
        assert_rules: assert_rules.clone(),
        findings,
        prices: prices.clone(),
        default_commodity: default_commodity.clone(),
        decimal_mark: *decimal_mark,
        leading_comment: leading_comment.clone(),
        joined_types: joined_types.clone(),
    }
}

/// `txn` (one of `journal`'s) as [`apply_journal`] serves it — what the edit
/// path maps a served posting position back to a written one with.
///
/// # Errors
/// As [`apply`].
pub fn apply_in(journal: &Journal, txn: &Transaction) -> Result<Transaction, DecError> {
    let account_tags = crate::wire::account_tag_map(&journal.accounts);
    let inherited =
        |posting: &Posting| crate::wire::inherited_account_tags(&posting.account, &account_tags);
    apply_counted_with(&journal.auto_rules, txn, &inherited).map(|(applied, _)| applied)
}

/// How many postings each of `journal.auto_rules` generated across its
/// transactions (all zeros for a journal [`apply_journal`] never touched).
#[must_use]
pub fn generated_counts(journal: &Journal) -> Vec<usize> {
    let mut counts = vec![0; journal.auto_rules.len()];
    for posting in journal.transactions.iter().flat_map(|txn| &txn.postings) {
        if let Some(slot) = posting
            .generated
            .as_ref()
            .and_then(|origin| origin.rule())
            .and_then(|origin| counts.get_mut(origin.rule))
        {
            *slot += 1;
        }
    }
    counts
}

/// How many times each of `rules` fired on `txn`, read back from its
/// generated postings: a firing adds one posting per rule posting.
#[must_use]
pub fn firings(rules: &[AutoPostingRule], txn: &Transaction) -> Vec<usize> {
    let mut counts: Vec<usize> = vec![0; rules.len()];
    for posting in &txn.postings {
        if let Some(slot) = posting
            .generated
            .as_ref()
            .and_then(|origin| origin.rule())
            .and_then(|origin| counts.get_mut(origin.rule))
        {
            *slot += 1;
        }
    }
    counts
        .into_iter()
        .zip(rules)
        .map(|(count, rule)| count.checked_div(rule.postings.len()).unwrap_or(0))
        .collect()
}

/// Postings without an amount that a rule adds to one transaction and hledger
/// refuses there ([`refused_amountless`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Amountless {
    /// The balance group: regular, or balanced-virtual.
    pub group: PostingType,
    /// How many the rule writes in that group.
    pub written: usize,
    /// How many times the rule fired in the transaction.
    pub fired: usize,
}

/// How many postings of `group` in `rule` have no amount, so balance the rest.
#[must_use]
pub fn amountless(rule: &AutoPostingRule, group: PostingType) -> usize {
    rule.postings
        .iter()
        .filter(|posting| {
            posting.ptype == group
                && posting.amount == AutoAmount::Inferred
                && !posting.is_balance_assignment()
        })
        .count()
}

/// The balance groups in which hledger takes at most one amountless posting.
pub const AMOUNTLESS_GROUPS: [PostingType; 2] =
    [PostingType::Regular, PostingType::BalancedVirtual];

/// The rules whose amountless postings make hledger refuse a transaction on
/// which they fired `fired` times (one count per rule), by position in
/// `rules`. hledger infers an amountless posting from the whole TRANSACTION,
/// so it takes one per balance group from all the rules together, however
/// often each fired: "There can't be more than one real posting with no
/// amount", or "more than one balanced virtual posting" (hledger 2.0.99,
/// 2026-12-28). The transaction's own amountless posting doesn't count, and
/// `(virtual)` ones never do. Ledgeline balances each firing on its own, the
/// reading that `*-N` on that posting spells out.
#[must_use]
pub fn refused_amountless(rules: &[AutoPostingRule], fired: &[usize]) -> Vec<(usize, Amountless)> {
    AMOUNTLESS_GROUPS
        .into_iter()
        .flat_map(|group| {
            let adding: Vec<(usize, Amountless)> = rules
                .iter()
                .zip(fired)
                .enumerate()
                .filter(|(_, (_, fired))| **fired > 0)
                .map(|(index, (rule, &fired))| {
                    let written = amountless(rule, group);
                    (
                        index,
                        Amountless {
                            group,
                            written,
                            fired,
                        },
                    )
                })
                .filter(|(_, added)| added.written > 0)
                .collect();
            let total: usize = adding
                .iter()
                .map(|(_, added)| added.written * added.fired)
                .sum();
            if total > 1 { adding } else { Vec::new() }
        })
        .collect()
}

impl Amountless {
    /// What `rule` does in `transaction` (both named as the sentence needs
    /// them) that hledger refuses, and what to write instead.
    #[must_use]
    pub fn explain(&self, rule: &str, transaction: &str) -> String {
        let kind = match self.group {
            PostingType::BalancedVirtual => "balanced virtual",
            PostingType::Regular | PostingType::Virtual => "real",
        };
        let refusal = format!("(\"There can't be more than one {kind} posting with no amount\")");
        match (self.written, self.fired) {
            (1, 1) => format!(
                "{rule} and another rule each add a posting without an amount to {transaction}, \
                 which hledger refuses {refusal}. Ledgeline balances each rule on its own; give \
                 that posting an explicit `*-N` amount to read the same in hledger."
            ),
            (1, fired) => format!(
                "{rule} fires {fired} times in {transaction} with an amountless posting, which \
                 hledger refuses {refusal}. Ledgeline balances each firing on its own; give that \
                 posting an explicit `*-N` amount to read the same in hledger."
            ),
            (written, fired) => {
                let which = if fired == 1 { "all but one" } else { "each" };
                format!(
                    "{rule} adds {} postings without an amount to {transaction}, which hledger \
                     refuses {refusal}. Give {which} of them an amount.",
                    written * fired
                )
            }
        }
    }
}

/// Something wrong with one `=` rule of a journal — what the Problems drawer
/// and Settings › Automatic postings show.
/// Never a refused journal: hledger refuses all but the last, Ledgeline reads
/// on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleProblem {
    /// The rule adds an amountless posting to the transaction at `position`
    /// where hledger allows no more ([`refused_amountless`]).
    Refused {
        /// 0-based position in [`Journal::transactions`].
        position: usize,
        /// What it adds.
        amountless: Amountless,
    },
    /// The rule's postings leave the transaction at `position` unbalanced by
    /// `residual` (rendered), which hledger refuses under `--auto`. Not
    /// reported beside a [`Self::Refused`] in the same balance group.
    Unbalanced {
        /// 0-based position in [`Journal::transactions`].
        position: usize,
        /// What the generated postings sum to, as hledger would print it.
        residual: String,
    },
    /// The rule matches the transaction at `position` and one of its postings
    /// is a balance assignment, which hledger refuses. Ledgeline doesn't apply
    /// the rule anywhere.
    Assignment {
        /// 0-based position in [`Journal::transactions`].
        position: usize,
    },
    /// The rule posts to `account`, which no `account` directive declares and
    /// no transaction or periodic rule uses — very likely a typo. hledger
    /// accepts it, so this is a warning.
    UnknownAccount {
        /// The account as the rule writes it.
        account: String,
    },
}

/// One [`RuleProblem`] of rule number `rule` in [`Journal::auto_rules`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleFinding {
    /// The rule's position in [`Journal::auto_rules`].
    pub rule: usize,
    /// What is wrong.
    pub problem: RuleProblem,
}

impl RuleFinding {
    /// The sentence the Problems drawer shows, naming the rule.
    #[must_use]
    pub fn message(&self, journal: &Journal) -> String {
        let rule = journal.auto_rules.get(self.rule).map_or_else(
            || "an automatic posting rule".to_string(),
            |rule| {
                let file = rule
                    .source_file
                    .file_name()
                    .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
                format!(
                    "the automatic posting rule `= {}` ({file}:{})",
                    rule.query.raw(),
                    rule.source_span.0.line
                )
            },
        );
        match &self.problem {
            RuleProblem::Refused { amountless, .. } => format!(
                "Under --auto, {}",
                amountless.explain(&rule, "this transaction")
            ),
            RuleProblem::Unbalanced { residual, .. } => format!(
                "Under --auto, {rule} leaves this transaction unbalanced: its postings sum \
                 to {residual}, and hledger refuses the journal. Balance the rule's postings, \
                 or leave one of them without an amount."
            ),
            RuleProblem::Assignment { .. } => format!(
                "Under --auto, {rule} would add a posting with a balance but no amount to this \
                 transaction, which hledger refuses (\"Balance assignments and auto postings may \
                 not be combined\"). Ledgeline doesn't apply the rule; give that posting an \
                 amount."
            ),
            RuleProblem::UnknownAccount { account } => format!(
                "{} posts to {account}, which no account directive declares and no \
                 transaction uses. Is it a typo?",
                capitalized(&rule)
            ),
        }
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// Every [`RuleFinding`] in `journal` — an [`apply_journal`] result, or a raw
/// journal, which can only have [`RuleProblem::UnknownAccount`] findings
/// since no rule fired in it. In rule order, then transaction order.
#[must_use]
pub fn rule_findings(journal: &Journal) -> Vec<RuleFinding> {
    let mut findings = Vec::new();
    for (position, txn) in journal.transactions.iter().enumerate() {
        let fired = firings(&journal.auto_rules, txn);
        findings.extend(
            refused_amountless(&journal.auto_rules, &fired)
                .into_iter()
                .map(|(rule, amountless)| RuleFinding {
                    rule,
                    problem: RuleProblem::Refused {
                        position,
                        amountless,
                    },
                }),
        );
    }
    // hledger never gets to the balance of a group it refuses, and the advice
    // for an unbalanced one (leave a posting without an amount) is wrong there.
    let refused: std::collections::HashSet<(usize, bool)> = findings
        .iter()
        .filter_map(|finding| match &finding.problem {
            RuleProblem::Refused {
                position,
                amountless,
            } => Some((*position, amountless.group == PostingType::Regular)),
            _ => None,
        })
        .collect();
    for failure in crate::parse::check_generated_balances(journal).unwrap_or_default() {
        if refused.contains(&(
            failure.transaction_index,
            failure.group == PostingType::Regular,
        )) {
            continue;
        }
        let txn = &journal.transactions[failure.transaction_index];
        let mut rules: Vec<usize> = txn
            .postings
            .iter()
            .filter(|posting| posting.ptype == failure.group)
            .filter_map(|posting| posting.generated.as_ref().and_then(|origin| origin.rule()))
            .map(|origin| origin.rule)
            .collect();
        rules.sort_unstable();
        rules.dedup();
        let residual = failure
            .residual
            .iter()
            .map(|amount| {
                crate::assertions::render_amount(amount.quantity, &amount.commodity, &amount.style)
            })
            .collect::<Vec<_>>()
            .join(", ");
        findings.extend(rules.into_iter().map(|rule| RuleFinding {
            rule,
            problem: RuleProblem::Unbalanced {
                position: failure.transaction_index,
                residual: residual.clone(),
            },
        }));
    }
    for finding in &journal.findings {
        if let (FindingKind::AutoRule, Some(position)) = (finding.kind, finding.transaction)
            && let Some(rule) = journal.auto_rules.iter().position(|rule| {
                rule.source_span.0.line == finding.line && rule.source_file == finding.source_file
            })
        {
            findings.push(RuleFinding {
                rule,
                problem: RuleProblem::Assignment { position },
            });
        }
    }
    let known = known_accounts(journal);
    for (rule, auto_rule) in journal.auto_rules.iter().enumerate() {
        let mut seen: Vec<&str> = Vec::new();
        for posting in &auto_rule.postings {
            let account = posting.account.as_str();
            if account.contains("%account") || known.contains(account) || seen.contains(&account) {
                continue;
            }
            seen.push(account);
            findings.push(RuleFinding {
                rule,
                problem: RuleProblem::UnknownAccount {
                    account: account.to_string(),
                },
            });
        }
    }
    findings.sort_by_key(|finding| finding.rule);
    findings
}

/// Every account the journal names outside its `=` rules — declared, posted
/// to by a written posting, or by a periodic rule — with every ancestor of
/// each, since `expenses` exists wherever `expenses:food` does.
pub(crate) fn known_accounts(journal: &Journal) -> std::collections::HashSet<&str> {
    let names = journal
        .accounts
        .iter()
        .map(|decl| decl.name.0.as_str())
        .chain(
            journal
                .transactions
                .iter()
                .flat_map(|txn| &txn.postings)
                .filter(|posting| posting.generated.is_none())
                .map(|posting| posting.account.0.as_str()),
        )
        .chain(
            journal
                .periodic_transactions
                .iter()
                .flat_map(|periodic| &periodic.postings)
                .map(|posting| posting.account.0.as_str()),
        );
    let mut known = std::collections::HashSet::new();
    for name in names {
        let mut at = name.len();
        known.insert(name);
        while let Some(colon) = name[..at].rfind(':') {
            known.insert(&name[..colon]);
            at = colon;
        }
    }
    known
}

/// The postings `rule` (number `index` of its list) adds below `matched`.
fn generate(
    rule: &AutoPostingRule,
    index: usize,
    matched: &Posting,
) -> Result<Vec<Posting>, DecError> {
    let marker = format!("= {}", rule.query.raw());
    let origin = Arc::new(Generated::Rule(RuleRef {
        rule: index,
        source_file: rule.source_file.clone(),
        line: rule.source_span.0.line,
        query: rule.query.raw().to_string(),
    }));
    let mut generated = rule
        .postings
        .iter()
        .map(|auto| {
            let mut tags = auto.tags.clone();
            tags.push((GENERATED_POSTING_TAG.to_string(), marker.clone()));
            tags.push((HIDDEN_GENERATED_POSTING_TAG.to_string(), marker.clone()));
            Ok(Posting {
                account_as_written: None,
                status: auto.status,
                ptype: auto.ptype,
                account: AccountName(auto.account.replace("%account", &matched.account.0)),
                amounts: amounts(auto, matched, &rule.query)?,
                balance_assertion: auto.balance_assertion.clone(),
                date: matched.date.clone(),
                date2: matched.date2.clone(),
                comment: auto.comment.clone(),
                tags,
                generated: Some(Arc::clone(&origin)),
                elided: false,
                lot: None,
                lot_marks: crate::model::LotMarks::default(),
            })
        })
        .collect::<Result<Vec<_>, DecError>>()?;
    // Fill each amountless posting from its balance group.
    for (at, auto) in rule.postings.iter().enumerate() {
        if auto.amount != AutoAmount::Inferred {
            continue;
        }
        let group = |ptype: PostingType| match auto.ptype {
            PostingType::Virtual => false,
            own => ptype == own,
        };
        // AT COST, as hledger infers it and as the parser balances a written
        // transaction: `1 EUR @ $1.10` is balanced by `$-1.10`, not `-1 EUR`.
        let mut sums: BTreeMap<&Commodity, (&AmountStyle, Dec)> = BTreeMap::new();
        for (other, posting) in generated.iter().enumerate() {
            if other == at
                || !group(posting.ptype)
                || rule.postings[other].amount == AutoAmount::Inferred
            {
                continue;
            }
            for amount in &posting.amounts {
                let (commodity, quantity, style) = crate::parse::cost_value(amount)?;
                let entry = sums
                    .entry(commodity)
                    .or_insert_with(|| (style, Dec::new(0, 0)));
                entry.1 = entry.1.add(quantity)?;
            }
        }
        let balancing = sums
            .into_iter()
            .map(|(commodity, (style, sum))| {
                Ok(Amount {
                    commodity_as_written: None,
                    commodity: commodity.clone(),
                    quantity: sum.neg()?,
                    style: style.clone(),
                    cost: None,
                    lot: None,
                })
            })
            .collect::<Result<Vec<_>, DecError>>()?;
        generated[at].amounts = if balancing.is_empty() {
            zero_like(matched)
        } else {
            balancing
        };
    }
    Ok(generated)
}

/// What one rule posting writes for `matched`, before inference. A `*N`
/// multiplier scales only the matched posting's amounts that the rule's
/// `cur:` and `amt:` terms admit ([`Query::matches_amount`]).
fn amounts(auto: &AutoPosting, matched: &Posting, query: &Query) -> Result<Vec<Amount>, DecError> {
    match &auto.amount {
        AutoAmount::Fixed(amount) => Ok(vec![amount.clone()]),
        AutoAmount::Scale { factor, commodity } => matched
            .amounts
            .iter()
            .filter(|amount| query.matches_amount(amount))
            .map(|amount| {
                let quantity = amount.quantity.mul(*factor)?;
                Ok(match commodity {
                    // The rule's own cost, or none, in place of the matched
                    // posting's: a unit cost as written, a `@@` total too, on
                    // the FACTOR's side whatever the matched amount's sign
                    // (`*2 EUR @@ $7` on `-10 EUR` is `-20 EUR @@ $-7`, which
                    // costs `$7`: hledger 2.0.99, 2026-12-28).
                    Some(template) => {
                        let mut own = template.clone();
                        if let Some(cost) = &mut own.cost
                            && cost.kind == CostKind::Total
                            && amount.quantity.mantissa < 0
                        {
                            cost.amount.quantity = cost.amount.quantity.neg()?;
                        }
                        Amount { quantity, ..own }
                    }
                    None => Amount {
                        quantity,
                        cost: amount
                            .cost
                            .as_ref()
                            .map(|cost| -> Result<_, DecError> {
                                let mut cost = cost.as_ref().clone();
                                // A total takes the amount's sign where it is
                                // read (`Amount::at_cost`), so only its size
                                // scales here.
                                if cost.kind == CostKind::Total {
                                    cost.amount.quantity =
                                        cost.amount.quantity.mul(factor.abs()?)?;
                                }
                                Ok(Box::new(cost))
                            })
                            .transpose()?,
                        ..amount.clone()
                    },
                })
            })
            .collect(),
        AutoAmount::Inferred => Ok(Vec::new()),
    }
}

/// A zero in `matched`'s first commodity — what an amountless posting with
/// nothing to balance reads as (`$0`, as hledger prints it).
fn zero_like(matched: &Posting) -> Vec<Amount> {
    matched
        .amounts
        .first()
        .map(|like| Amount {
            quantity: Dec::new(0, 0),
            cost: None,
            ..like.clone()
        })
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_journal;

    /// `(account, amount as "commodity mantissa/places")` per posting of the
    /// first transaction of `journal` once its rules are applied.
    fn applied(journal: &str) -> Vec<(String, String)> {
        let journal = parse_journal(journal, "a.journal").expect("parses");
        let txn = apply(&journal.auto_rules, &journal.transactions[0]).expect("applies");
        txn.postings
            .iter()
            .map(|posting| {
                let amounts: Vec<String> = posting
                    .amounts
                    .iter()
                    .map(|amount| format!("{}{}", amount.commodity.0, show(amount.quantity)))
                    .collect();
                (posting.account.0.clone(), amounts.join("+"))
            })
            .collect()
    }

    /// `-33.333`, `1200` — a decimal as written, trailing zeros dropped.
    fn show(quantity: Dec) -> String {
        let q = quantity.normalized();
        let digits = q.mantissa.unsigned_abs().to_string();
        let places = q.places as usize;
        let sign = if q.mantissa < 0 { "-" } else { "" };
        if places == 0 {
            return format!("{sign}{digits}");
        }
        let padded = format!("{digits:0>width$}", width = places + 1);
        let (whole, fraction) = padded.split_at(padded.len() - places);
        format!("{sign}{whole}.{fraction}")
    }

    fn rows(rows: &[(&str, &str)]) -> Vec<(String, String)> {
        rows.iter()
            .map(|(a, b)| ((*a).to_string(), (*b).to_string()))
            .collect()
    }

    /// The user's own rules (2026-10-28), on a forecast-shaped transaction:
    /// `hledger print --auto` inserts the pair below the matched posting, the
    /// amountless leg balancing the multiplied one.
    #[test]
    fn a_commission_rule_inserts_its_pair_below_the_sale_as_hledger_does() {
        let got = applied(
            "= revenue:sales tag:_generated-transaction\n\
             \x20   expenses:people-costs:sales-commission:residual  *-0.03\n\
             \x20   assets:mercury:checking\n\
             \n\
             2027-04-01 Lucid Software  ; _generated-transaction: ~ every 1st Apr\n\
             \x20   revenue:sales            $-40000\n\
             \x20   assets:mercury:checking\n",
        );
        assert_eq!(
            got,
            rows(&[
                ("revenue:sales", "$-40000"),
                ("expenses:people-costs:sales-commission:residual", "$1200"),
                ("assets:mercury:checking", "$-1200"),
                ("assets:mercury:checking", "$40000"),
            ])
        );
    }

    /// The forecast-only tag keeps a rule off a recorded transaction.
    #[test]
    fn a_forecast_only_rule_leaves_a_recorded_transaction_alone() {
        let journal = parse_journal(
            "= revenue:sales tag:_generated-transaction\n    (x)  *0.1\n\n\
             2026-10-01 real\n    revenue:sales  $-100\n    assets:checking\n",
            "r.journal",
        )
        .expect("parses");
        let txn = &journal.transactions[0];
        assert_eq!(&apply(&journal.auto_rules, txn).expect("applies"), txn);
    }

    /// `hledger print --auto` over this exact journal (2026-10-27): rules in
    /// order, the later one matching the earlier one's output, multipliers
    /// exact, a commodity replaced, an amountless regular leg balancing its
    /// regular group and an amountless balanced-virtual one its own.
    #[test]
    fn chained_rules_multipliers_and_groups_match_hledger() {
        let got = applied(
            "= revenue:sales\n\
             \x20   (tax)  *0.1 USD\n\
             \x20   [budget:a]   $10\n\
             \x20   [budget:b]\n\
             \n\
             = acct:^tax$\n\
             \x20   (seen)  *1\n\
             \n\
             2026-10-01 sale\n\
             \x20   revenue:sales     $-333.33\n\
             \x20   assets:checking\n",
        );
        assert_eq!(
            got,
            rows(&[
                ("revenue:sales", "$-333.33"),
                ("tax", "USD-33.333"),
                ("seen", "USD-33.333"),
                ("budget:a", "$10"),
                ("budget:b", "$-10"),
                ("assets:checking", "$333.33"),
            ])
        );
    }

    /// `*N` scales only the matched posting's amounts the query's `cur:` and
    /// `amt:` terms admit; none admitted leaves the generated posting
    /// amountless. `hledger print --auto` over each (2.0.99, 2026-12-19).
    #[test]
    fn a_multiplier_scales_only_the_amounts_the_query_admits() {
        let entry = "\n2017-12-14\n  revenue:job   -10 USD\n  revenue:job  -100 EUR\n  \
                     revenue:job  -300 CAD\n  assets\n";
        let generated = |query: &str| {
            applied(&format!("= assets {query}\n  (b)  *2\n{entry}"))
                .into_iter()
                .filter(|(account, _)| account == "b")
                .map(|(_, amounts)| amounts)
                .collect::<Vec<_>>()
        };
        assert_eq!(generated("cur:USD"), ["USD20"]);
        assert_eq!(generated("amt:>50"), ["EUR200+CAD600"]);
        assert_eq!(generated("not:amt:>500 cur:(EUR|CAD)"), ["EUR200+CAD600"]);
        assert_eq!(generated("cur:USD amt:>50"), [""]);
        assert_eq!(generated(""), ["USD20+EUR200+CAD600"]);
    }

    /// `%account`, a bare number staying commodity-less, and a rule firing
    /// once per posting on a transaction-level query — `hledger print --auto`
    /// over this journal (2026-10-28).
    #[test]
    fn percent_account_bare_numbers_and_per_posting_firing() {
        let got = applied(
            "= desc:fee\n    (%account:fee)  2\n\n\
             2026-01-01 fee\n    expenses:bank  €5\n    assets:checking\n",
        );
        assert_eq!(
            got,
            rows(&[
                ("expenses:bank", "€5"),
                ("expenses:bank:fee", "2"),
                ("assets:checking", "€-5"),
                ("assets:checking:fee", "2"),
            ])
        );
    }

    /// Generated postings and the touched transaction carry hledger's tags.
    #[test]
    fn generated_postings_and_their_transaction_are_tagged() {
        let journal = parse_journal(
            "= food\n    (budget:food)  *-1\n\n2026-01-01 x\n    expenses:food  $5\n    assets:cash\n",
            "t.journal",
        )
        .expect("parses");
        let txn = apply(&journal.auto_rules, &journal.transactions[0]).expect("applies");
        let generated = &txn.postings[1];
        assert!(
            generated
                .tags
                .contains(&("generated-posting".to_string(), "= food".to_string()))
        );
        assert!(
            generated
                .tags
                .contains(&("_generated-posting".to_string(), "= food".to_string()))
        );
        assert!(
            txn.tags
                .iter()
                .any(|(tag, _)| tag == "modified-transaction")
        );
        assert!(
            !txn.postings[0]
                .tags
                .iter()
                .any(|(tag, _)| tag == "generated-posting")
        );
    }

    /// A rule this engine cannot evaluate is carried but never fires.
    #[test]
    fn an_unsupported_rule_never_fires() {
        let journal = parse_journal(
            "= inacct:food\n    (x)  1\n\n2026-01-01 x\n    expenses:food  $5\n    assets:cash\n",
            "u.journal",
        )
        .expect("parses");
        assert_eq!(journal.auto_rules.len(), 1);
        assert!(journal.auto_rules[0].query.unsupported().is_some());
        let txn = &journal.transactions[0];
        assert_eq!(&apply(&journal.auto_rules, txn).expect("applies"), txn);
    }

    /// `change:` and `balance:` test report rows, not postings, so a rule
    /// holding one fires as if it weren't there: `hledger print --auto`
    /// adds `(budget:food) $-5` to this $5 lunch under `= food change:>100`
    /// (hledger 2.0.99, 2026-12-22).
    #[test]
    fn a_row_term_in_a_rule_matches_every_posting() {
        let journal = parse_journal(
            "= food change:>100\n    (budget:food)  *-1\n\n2026-01-01 lunch\n    expenses:food  $5\n    assets:cash\n",
            "c.journal",
        )
        .expect("parses");
        assert!(journal.auto_rules[0].query.unsupported().is_none());
        let applied = apply(&journal.auto_rules, &journal.transactions[0]).expect("applies");
        let added = applied
            .postings
            .iter()
            .find(|p| p.account.0 == "budget:food")
            .expect("the rule fired");
        assert_eq!(added.amounts[0].commodity.0, "$");
        assert_eq!(show(added.amounts[0].quantity), "-5");
    }

    /// A factor followed by an exponent, a cost or an assertion still names
    /// no commodity, so the product keeps the matched one and its cost —
    /// `hledger print --auto` over this journal prints `$1000`, `$1`, `$5`
    /// and, on `10 EUR @@ $12`, `1000 EUR @@ $1200` (2026-10-28).
    #[test]
    fn a_factor_with_an_exponent_cost_or_assertion_keeps_the_matched_commodity() {
        let rules = "= expenses:food\n\
             \x20   (budget:a)  *1e2\n\
             \x20   (budget:b)  *0.1 @ 2 EUR\n\
             \x20   (budget:c)  *0.5 = $5\n\n";
        let got = applied(&format!(
            "{rules}2026-01-01 lunch\n    expenses:food  $10\n    assets:cash\n"
        ));
        assert_eq!(
            got,
            rows(&[
                ("expenses:food", "$10"),
                ("budget:a", "$1000"),
                ("budget:b", "$1"),
                ("budget:c", "$5"),
                ("assets:cash", "$-10"),
            ])
        );

        let journal = parse_journal(
            &format!("{rules}2026-01-02 euro\n    expenses:food  10 EUR @@ $12\n    assets:cash\n"),
            "e.journal",
        )
        .expect("parses");
        let txn = apply(&journal.auto_rules, &journal.transactions[0]).expect("applies");
        let exponent = &txn.postings[1].amounts[0];
        assert_eq!(exponent.commodity.0, "EUR");
        assert_eq!(show(exponent.quantity), "1000");
        let cost = exponent.cost.as_deref().expect("the matched cost is kept");
        assert_eq!(cost.kind, CostKind::Total);
        assert_eq!(
            (cost.amount.commodity.0.as_str(), show(cost.amount.quantity)),
            ("$", "1200".to_string())
        );
    }

    /// A negative factor turns an amount and its `@@` total around once, not
    /// twice: `hledger -B reg --auto budget` over these journals books
    /// `$-60` and `$60`, and `$24` for a returned `-20 EUR @@ $24` taken
    /// back (hledger 2.0.99, 2026-12-27).
    #[test]
    fn a_negative_factor_keeps_a_total_cost_on_its_amounts_side() {
        for (matched, budget, pool) in [
            ("50 EUR @@ $60", "$-60", "$60"),
            ("50 EUR @ $1.20", "$-60", "$60"),
            ("-20 EUR @@ $24", "$24", "$-24"),
        ] {
            let journal = parse_journal(
                &format!(
                    "= expenses:food\n    budget:food  *-1\n    budget:pool\n\n\
                     2026-01-05 dinner\n    expenses:food  {matched}\n    assets:cash\n"
                ),
                "n.journal",
            )
            .expect("parses");
            let txn = apply(&journal.auto_rules, &journal.transactions[0]).expect("applies");
            let at_cost = |posting: &Posting| {
                let (commodity, quantity) = posting.amounts[0].at_cost().expect("no overflow");
                format!("{}{}", commodity.0, show(quantity))
            };
            assert_eq!(at_cost(&txn.postings[1]), budget, "{matched}");
            assert_eq!(at_cost(&txn.postings[2]), pool, "{matched}");
        }
    }

    /// A negative multiplier turns the quantity and what it costs, not the
    /// `@@` total written. `hledger print --auto` over this journal gives
    /// `90 EUR @@ $100`, `-180 EUR @@ $200`, `-30 EUR @@ $33` and `60 EUR @@
    /// $66`, and `bal -B` costs the mirror `$100` and `$-33` (hledger 2.0.99,
    /// 2026-12-27).
    #[test]
    fn a_negative_multiplier_keeps_the_total_cost_as_written() {
        let journal = parse_journal(
            "= assets:eur\n\
             \x20   (mirror)  *-1\n\
             \x20   (twice)   *2\n\n\
             2026-01-01 sell\n    assets:eur  -90 EUR @@ $100\n    assets:usd  $100\n\n\
             2026-01-02 buy\n    assets:eur  30 EUR @@ $33\n    assets:usd  $-33\n",
            "mirror.journal",
        )
        .expect("parses");
        let costs: Vec<[String; 3]> = journal
            .transactions
            .iter()
            .flat_map(|txn| apply(&journal.auto_rules, txn).expect("applies").postings)
            .filter(|posting| posting.generated.is_some())
            .map(|posting| {
                let amount = &posting.amounts[0];
                let cost = amount.cost.as_deref().expect("the cost is kept");
                let (_, worth) = amount.at_cost().expect("no overflow");
                [amount.quantity, cost.amount.quantity, worth].map(show)
            })
            .collect();
        assert_eq!(
            costs,
            [
                ["90", "100", "100"],
                ["-180", "200", "-200"],
                ["-30", "33", "-33"],
                ["60", "66", "66"],
            ]
        );
    }

    /// A rule posting naming its own commodity gets the cost written after it,
    /// and an amountless sibling balances at that: `hledger print --auto -x`
    /// and `bal --auto -B` over each (2.0.99, 2026-12-28).
    #[test]
    fn a_rule_s_own_cost_is_on_the_posting_it_generates() {
        for (matched, written, quantity, cost, worth) in [
            ("10 EUR @ $5", "*2 EUR @ $3", "20", Some("3"), "60"),
            ("10 EUR", "*-2 EUR @ $3", "-20", Some("3"), "-60"),
            ("-10 EUR @@ $30", "*2 GBP @ $3", "-20", Some("3"), "-60"),
            ("-10 EUR @@ $30", "*-2 EUR @ $3", "20", Some("3"), "60"),
            ("10 EUR @ $3", "*2 EUR @@ $7", "20", Some("7"), "7"),
            ("10 EUR @ $3", "*-2 EUR @@ $7", "-20", Some("7"), "-7"),
            ("-10 EUR @@ $30", "*2 EUR @@ $7", "-20", Some("-7"), "7"),
            ("-10 EUR @@ $30", "*-2 EUR @@ $7", "20", Some("-7"), "-7"),
            ("10 EUR @ $3", "*2 EUR @@ $-7", "20", Some("-7"), "-7"),
            ("10 EUR @ $3", "*2 EUR", "20", None, "20"),
        ] {
            let journal = parse_journal(
                &format!(
                    "= expenses:food\n    budget:food  {written}\n    budget:pool\n\n\
                     2026-01-01 lunch\n    expenses:food  {matched}\n    assets:cash\n"
                ),
                "own.journal",
            )
            .expect("parses");
            let txn = apply(&journal.auto_rules, &journal.transactions[0]).expect("applies");
            let amount = &txn.postings[1].amounts[0];
            let case = format!("{written} on {matched}");
            assert_eq!(show(amount.quantity), quantity, "{case}");
            assert_eq!(
                amount
                    .cost
                    .as_deref()
                    .map(|cost| show(cost.amount.quantity)),
                cost.map(str::to_string),
                "{case}"
            );
            assert_eq!(show(amount.at_cost().expect("costs").1), worth, "{case}");
            let pool = &txn.postings[2].amounts[0];
            assert_eq!(show(pool.quantity.neg().expect("negates")), worth, "{case}");
        }
    }

    /// The amountless leg balances the scaled one AT COST. `hledger print
    /// --auto` over these journals books `assets:cash $-1.10`, `$-2.20`
    /// (`@@`) and `$-0.55` (`*0.5`), and refuses the `-1 EUR` this used to
    /// infer (2026-10-28).
    #[test]
    fn an_amountless_leg_balances_a_costed_match_at_cost_as_hledger_does() {
        for (factor, matched, cash) in [
            ("1", "1 EUR @ $1.10", "$-1.1"),
            ("1", "2 EUR @@ $2.20", "$-2.2"),
            ("0.5", "1 EUR @ $1.10", "$-0.55"),
        ] {
            let text = format!(
                "= assets:stock\n    expenses:fee  *{factor}\n    assets:cash\n\n\
                 2026-01-01 buy\n    assets:stock  {matched}\n    assets:bank\n"
            );
            let got = applied(&text);
            assert_eq!(
                got[2],
                ("assets:cash".to_string(), cash.to_string()),
                "{text}"
            );
            let journal = apply_journal(&parse_journal(&text, "c.journal").expect("parses"));
            let generated = &journal.transactions[0].postings[2];
            assert_eq!(generated.amounts[0].cost, None, "{text}");
            assert_eq!(generated.amounts[0].style.precision, 2, "{text}");
            assert!(
                crate::parse::check_generated_balances(&journal)
                    .expect("checks")
                    .is_empty(),
                "{text}"
            );
        }
    }

    /// A balance assertion on a rule posting rides on every posting it
    /// generates and is checked there. `hledger print --auto` refuses the
    /// first journal at `:2:18` ("asserted $5, calculated $1") and the second
    /// at the SECOND lunch, where `*0.1 = $1` (still `$1`, not a bare `1`)
    /// has made `$2` (2026-10-28).
    #[test]
    fn a_rule_posting_s_balance_assertion_is_checked_as_hledger_checks_it() {
        let failures = |text: &str| {
            let journal = parse_journal(text, "sw3.journal").expect("parses");
            crate::assertions::check_balance_assertions(&apply_journal(&journal)).expect("checks")
        };
        let lunch = "\n2026-01-01 lunch\n    expenses:food  $10\n    assets:cash\n";

        let fixed = failures(&format!(
            "= expenses:food\n    assets:x  $1 = $5\n    assets:cash\n{lunch}"
        ));
        let [failure] = fixed.as_slice() else {
            panic!("one failure, got {fixed:?}")
        };
        assert_eq!(failure.account.0, "assets:x");
        assert_eq!(
            (show(failure.asserted), show(failure.calculated)),
            ("5".into(), "1".into())
        );
        assert_eq!((failure.position.line, failure.position.column), (2, 18));

        let scaled = failures(&format!(
            "= expenses:food\n    assets:x  *0.1 = $1\n    assets:cash\n{lunch}\
             \n2026-01-02 lunch\n    expenses:food  $10\n    assets:cash\n"
        ));
        let [failure] = scaled.as_slice() else {
            panic!("one failure, got {scaled:?}")
        };
        assert_eq!(failure.transaction_index, 1);
        assert_eq!(failure.commodity.0, "$");
        assert_eq!(
            (show(failure.asserted), show(failure.calculated)),
            ("1".into(), "2".into())
        );

        // Without `--auto` nothing is generated, so nothing is asserted.
        let raw = parse_journal(
            &format!("= expenses:food\n    assets:x  $1 = $5\n    assets:cash\n{lunch}"),
            "raw.journal",
        )
        .expect("parses");
        assert!(
            crate::assertions::check_balance_assertions(&raw)
                .expect("checks")
                .is_empty()
        );
    }

    /// Under `D $1000.00` a bare factor still keeps the matched commodity:
    /// `D` is what a bare number adopts, not a commodity it writes —
    /// `hledger print --auto` prints `1000 EUR` here (2026-10-28).
    #[test]
    fn a_default_commodity_does_not_re_denominate_a_bare_factor() {
        let got = applied(
            "D $1000.00\n\n= expenses:food\n    (budget:a)  *1e2\n    (budget:b)  *0.1 EUR\n\n\
             2026-01-01 x\n    expenses:food  10 EUR\n    assets:cash\n",
        );
        assert_eq!(
            got,
            rows(&[
                ("expenses:food", "EUR10"),
                ("budget:a", "EUR1000"),
                ("budget:b", "EUR1"),
                ("assets:cash", "EUR-10"),
            ])
        );
    }

    /// The user's payroll-tax rule over per-person CHILD accounts, all in one
    /// transaction: each child's posting gets its own 10% and its own
    /// balancing leg. Those are the figures `hledger print --auto` prints for
    /// this journal once the leg is spelled `*-0.1` (2026-10-28) — with the
    /// leg left amountless hledger refuses the transaction instead, which is
    /// what `refused_amountless` reports.
    #[test]
    fn a_parent_account_rule_taxes_each_child_account_on_its_own() {
        let payroll = "\n2027-01-01 payroll  ; _generated-transaction: ~ monthly\n\
             \x20   expenses:people-costs:wages-salaries:george   $6000\n\
             \x20   expenses:people-costs:wages-salaries:john     $5000\n\
             \x20   assets:mercury:checking\n";
        let want = rows(&[
            ("expenses:people-costs:wages-salaries:george", "$6000"),
            ("expenses:people-costs:payroll-tax", "$600"),
            ("assets:mercury:checking", "$-600"),
            ("expenses:people-costs:wages-salaries:john", "$5000"),
            ("expenses:people-costs:payroll-tax", "$500"),
            ("assets:mercury:checking", "$-500"),
            ("assets:mercury:checking", "$-11000"),
        ]);
        for leg in ["assets:mercury:checking", "assets:mercury:checking  *-0.1"] {
            let rule = format!(
                "= expenses:people-costs:wages-salaries tag:_generated-transaction\n    \
                 expenses:people-costs:payroll-tax  *0.1\n    {leg}\n"
            );
            let text = format!("{rule}{payroll}");
            assert_eq!(applied(&text), want, "{leg}");
            let journal = parse_journal(&text, "p.journal").expect("parses");
            let (_, fired) =
                apply_counted(&journal.auto_rules, &journal.transactions[0]).expect("applies");
            assert_eq!(fired, [2], "{leg}");
            assert_eq!(
                refused_amountless(&journal.auto_rules, &fired).is_empty(),
                leg.contains('*'),
                "hledger refuses only the amountless spelling: {leg}"
            );
        }
    }
}
