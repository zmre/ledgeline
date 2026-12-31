//! One transaction in the SPA's domain shape (`web/src/lib/domain/types.ts`
//! `Transaction`), and the lowercase search text the journal filter matches
//! against.
//!
//! Both reproduce what `web/src/lib/api/normalize.ts` used to build from the
//! hledger wire for EVERY transaction on every load:
//!
//! - an amount displays in its declared `commodity` style (precision a floor,
//!   never a cap) or else its own as-written style ([`DeclaredStyles`]);
//! - a cost is unsigned (hledger 1.52's JSON signs `@@` totals; the domain
//!   contract is the magnitude);
//! - comments are right-trimmed; a posting's tags include the account- and
//!   commodity-directive tags hledger attaches (`wire::posting_tags`);
//! - a regular posting has no `type` and an unasserting one no
//!   `balanceAssertion`, so the common case stays small; likewise only an
//!   elided posting carries `elided: true`.
//!
//! It also holds [`Transfers`]: which linked transfer pairs
//! collapse into one row, where that row sits under a filter, and the search
//! text it is found by. Every route that counts or positions rows asks it, so
//! they agree on what a row is.

use super::checks::WireFlag;
use super::wire::{DeclaredStyles, WireDec, WireStyle, js_trim_end};
use crate::decimal::Dec;
use crate::display::{MAX_DISPLAY_DECIMALS, format_amount};
use crate::matching::{self, PostingRef};
use crate::model::{
    Amount, AmountStyle, Commodity, CostKind, Generated, Journal, Posting, PostingType, Status,
    Transaction,
};
use crate::wire::{account_tag_map, posting_tags};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// A cost annotation: `@` per unit when `per`, `@@` total otherwise; `qty`
/// always the unsigned magnitude.
#[derive(Debug, Serialize)]
pub struct RowCost {
    commodity: String,
    qty: WireDec,
    per: bool,
}

/// One single-commodity amount.
#[derive(Debug, Serialize)]
pub struct RowAmount {
    commodity: String,
    qty: WireDec,
    style: WireStyle,
    #[serde(skip_serializing_if = "Option::is_none")]
    cost: Option<RowCost>,
    /// The lot annotation (`{2026-01-15, "L1", $50}`), when the amount has
    /// one. Additive: absent on every amount in a book without
    /// lots.
    #[serde(skip_serializing_if = "Option::is_none")]
    lot: Option<RowAmountLot>,
}

/// A lot annotation on an amount: every part optional (`{}` has none).
#[derive(Debug, Serialize)]
pub struct RowAmountLot {
    #[serde(skip_serializing_if = "Option::is_none")]
    date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    /// The cost as written: per unit (`{$50}`) or total (`{{$500}}`).
    #[serde(skip_serializing_if = "Option::is_none")]
    cost: Option<RowCost>,
}

/// A `=`/`==`/`=*`/`==*` balance assertion.
#[derive(Debug, Serialize)]
pub struct RowAssertion {
    amount: RowAmount,
    inclusive: bool,
    total: bool,
}

/// One posting.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RowPosting {
    account: String,
    amounts: Vec<RowAmount>,
    status: &'static str,
    comment: String,
    tags: Vec<(String, String)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    date: Option<String>,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    posting_type: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    balance_assertion: Option<RowAssertion>,
    /// The `=` rule that generated this posting ([`Posting::generated`]);
    /// absent for a posting written in the file — the common case, so it
    /// costs nothing on the wire unless `--auto` is in force.
    #[serde(skip_serializing_if = "Option::is_none")]
    generated: Option<RowRuleRef>,
    /// `true` when the file writes no amount here and `amounts` is the
    /// balancer's inference ([`Posting::elided`]), so an editor
    /// leaves the leg blank and a re-render keeps it auto-balancing. Absent
    /// otherwise — additive, so a client that does not know it reads the
    /// inferred amounts exactly as before.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    elided: bool,
    /// How hledger 2's lot tracking read this posting ([`Posting::lot`]);
    /// absent for a posting that moves no lot. Additive, for
    /// the journal's lot annotations and generated gain legs.
    #[serde(skip_serializing_if = "Option::is_none")]
    lot: Option<RowLot>,
    /// The amounts as the FILE writes them, for an editor:
    /// present on a written posting that carries a lot or that lot tracking
    /// processed, whose served `amounts` may hold an inferred basis or `@`,
    /// or a transfer's quantity with its fee split off. Each `cost` here is
    /// the one written, never one derived from a lot. Absent for an
    /// amountless (elided) posting and everywhere in a book without lots.
    #[serde(skip_serializing_if = "Option::is_none")]
    written: Option<Vec<RowAmount>>,
}

/// A posting's lot role, and the lots it moved.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RowLot {
    /// hledger's `ptype`: `acquire`, `dispose`, `transfer-from`,
    /// `transfer-to` or `gain`.
    role: &'static str,
    /// `true` when lot tracking generated the posting (an inferred gain leg,
    /// or a transfer fee it split off): the file does not write it, and a
    /// replace that echoes it back drops it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    generated: bool,
    /// One entry per lot moved, as `hledger print --lots` names them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    lots: Vec<RowLotFragment>,
}

/// One lot's part in a posting.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RowLotFragment {
    /// The lot subaccount, `assets:broker:{2026-01-15, $50}`.
    account: String,
    /// The lot's acquisition date.
    #[serde(skip_serializing_if = "Option::is_none")]
    date: Option<String>,
    /// The lot's label, when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    /// The quantity this lot moved, signed as posted.
    amount: RowAmount,
    /// The lot's per-unit cost basis.
    #[serde(skip_serializing_if = "Option::is_none")]
    basis: Option<RowAmount>,
}

/// Which `=` rule generated a posting: its position in the journal's rule list
/// (what Settings › Automatic postings focuses by) and its query as written.
/// The file is left out — the rule list names it, relative to the journal —
/// so a row never carries a path.
#[derive(Debug, Serialize)]
pub struct RowRuleRef {
    rule: usize,
    query: String,
}

/// One transaction, with the check findings anchored to it embedded as
/// `flags` (so a table row needs no second lookup).
#[derive(Debug, Serialize)]
pub struct Row<'a> {
    index: u32,
    date: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    date2: Option<String>,
    status: &'static str,
    code: String,
    description: String,
    comment: String,
    tags: Vec<(String, String)>,
    postings: Vec<RowPosting>,
    flags: Vec<WireFlag<'a>>,
    /// Where an entry made from included CSV data comes from; it is
    /// read-only. Absent for an entry a journal file holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    csv: Option<RowCsv>,
}

impl Row<'_> {
    /// Give it another index: a page of an import's entries counts from the
    /// first of them all.
    pub(crate) fn renumber(&mut self, index: usize) {
        self.index = u32::try_from(index).unwrap_or(u32::MAX);
    }
}

/// The CSV row behind an entry ([`Journal::csv_data`]), its files named from
/// the journal's folder and never by an absolute path.
#[derive(Debug, Serialize)]
pub struct RowCsv {
    file: String,
    /// The 1-based line the row starts on.
    line: u32,
    /// The rules file that converts it.
    rules: String,
}

/// Journal-wide inputs every row needs, built once per request (or per
/// snapshot) rather than once per transaction.
pub struct RowContext<'a> {
    declared: &'a DeclaredStyles,
    account_tags: HashMap<&'a str, &'a [(String, String)]>,
    commodity_tags: HashMap<&'a str, &'a [(String, String)]>,
    /// Each CSV file entries were made from: its name and its rules file's.
    csv: HashMap<&'a Path, (String, String)>,
}

impl<'a> RowContext<'a> {
    /// The tag tables of `journal`, and its declared styles.
    #[must_use]
    pub fn new(journal: &'a Journal, declared: &'a DeclaredStyles) -> Self {
        Self {
            declared,
            account_tags: account_tag_map(&journal.accounts),
            commodity_tags: journal
                .commodity_tags
                .iter()
                .map(|(commodity, tags)| (commodity.0.as_str(), tags.as_slice()))
                .collect(),
            csv: journal
                .data_files
                .iter()
                .filter_map(|data| {
                    let name = |file| crate::wire::journal_relative_name(journal, file);
                    let rules = name(data.rules.as_deref()?);
                    Some((data.path.as_path(), (name(&data.path), rules)))
                })
                .collect(),
        }
    }

    /// `txn` in the domain shape, carrying `flags`.
    #[must_use]
    pub fn row<'f>(&self, txn: &Transaction, flags: Vec<WireFlag<'f>>) -> Row<'f> {
        Row {
            index: txn.index.0,
            date: txn.date.clone(),
            date2: txn.date2.clone(),
            status: status_code(txn.status),
            code: txn.code.clone(),
            description: txn.description.clone(),
            comment: js_trim_end(&txn.comment).to_string(),
            tags: txn.tags.clone(),
            postings: txn
                .postings
                .iter()
                .filter(|posting| !crate::lots::is_assertion_carrier(posting))
                .map(|posting| self.posting(posting))
                .collect(),
            flags,
            csv: self
                .csv
                .get(txn.source_file.as_path())
                .map(|(file, rules)| RowCsv {
                    file: file.clone(),
                    line: txn.source_span.0.line,
                    rules: rules.clone(),
                }),
        }
    }

    fn posting(&self, posting: &Posting) -> RowPosting {
        RowPosting {
            account: posting.account.0.clone(),
            amounts: posting
                .amounts
                .iter()
                .map(|amount| self.amount(amount))
                .collect(),
            status: status_code(posting.status),
            comment: js_trim_end(&posting.comment).to_string(),
            tags: posting_tags(posting, &self.account_tags, &self.commodity_tags),
            date: posting.date.clone(),
            posting_type: match posting.ptype {
                PostingType::Regular => None,
                PostingType::Virtual => Some("virtual"),
                PostingType::BalancedVirtual => Some("balancedVirtual"),
            },
            balance_assertion: posting
                .balance_assertion
                .as_ref()
                .map(|assertion| RowAssertion {
                    amount: self.amount(&assertion.amount),
                    inclusive: assertion.inclusive,
                    total: assertion.total,
                }),
            generated: posting
                .generated
                .as_ref()
                .and_then(|origin| origin.rule())
                .map(|origin| RowRuleRef {
                    rule: origin.rule,
                    query: origin.query.clone(),
                }),
            elided: posting.elided,
            lot: posting.lot.as_deref().map(|lot| RowLot {
                role: lot.role.code(),
                generated: matches!(posting.generated.as_deref(), Some(Generated::Lots)),
                lots: lot
                    .fragments
                    .iter()
                    .map(|fragment| {
                        let lot = fragment.amount.lot.as_deref();
                        RowLotFragment {
                            account: fragment.account.clone(),
                            date: lot.and_then(|lot| lot.date.clone()),
                            label: lot.and_then(|lot| lot.label.clone()),
                            amount: self.amount(&fragment.amount),
                            basis: fragment
                                .amount
                                .lot_cost()
                                .map(|cost| self.amount(&cost.basis)),
                        }
                    })
                    .collect(),
            }),
            written: written_amounts(posting)
                .map(|amounts| amounts.iter().map(|a| self.written_amount(a)).collect()),
        }
    }

    /// An amount as the file writes it: its written cost only, and its lot.
    fn written_amount(&self, amount: &Amount) -> RowAmount {
        RowAmount {
            cost: amount.written_cost().map(|cost| RowCost {
                commodity: cost.amount.commodity.0.clone(),
                qty: magnitude(cost.amount.quantity).into(),
                per: cost.kind == CostKind::Unit,
            }),
            ..self.amount(amount)
        }
    }

    /// `quantity` of `commodity` as a [`RowAmount`], for a figure no posting
    /// wrote (a running balance, an assertion's calculated value). Displays in
    /// the declared style when there is one, else in `style` — either way with
    /// at least `quantity`'s own places, so no digit the sum holds is hidden.
    #[must_use]
    pub fn amount_of(
        &self,
        commodity: &Commodity,
        quantity: Dec,
        style: &AmountStyle,
    ) -> RowAmount {
        self.amount(&Amount {
            commodity_as_written: None,
            commodity: commodity.clone(),
            quantity,
            style: AmountStyle {
                precision: style.precision.max(quantity.places),
                ..style.clone()
            },
            cost: None,
            lot: None,
        })
    }

    fn amount(&self, amount: &Amount) -> RowAmount {
        RowAmount {
            commodity: amount.commodity.0.clone(),
            qty: amount.quantity.into(),
            style: WireStyle::from(&self.declared.display_style(amount)),
            // TODO: show the lot itself; until then its derived per-unit cost.
            // A cost inferred from the entry's amounts is left out, as
            // `hledger print` leaves it out: the row shows what the file says.
            cost: amount.shown_cost().map(|cost| RowCost {
                commodity: cost.amount.commodity.0.clone(),
                qty: cost
                    .amount
                    .quantity
                    .abs()
                    .unwrap_or(cost.amount.quantity)
                    .into(),
                per: cost.kind == CostKind::Unit,
            }),
            lot: amount.lot.as_deref().map(|lot| RowAmountLot {
                date: lot.date.clone(),
                label: lot.label.clone(),
                cost: lot.cost.as_ref().map(|cost| RowCost {
                    commodity: cost.amount.commodity.0.clone(),
                    qty: magnitude(cost.amount.quantity).into(),
                    per: cost.kind == CostKind::Unit,
                }),
            }),
        }
    }
}

/// `quantity` without its sign (itself when that overflows).
fn magnitude(quantity: Dec) -> Dec {
    quantity.abs().unwrap_or(quantity)
}

/// The amounts a posting's file writes, when an editor needs them told apart
/// from the served ones ([`RowPosting::written`]): a posting lot tracking
/// processed, or one that carries a lot of its own (an entry lot tracking
/// refused is served as written). `None` for a generated or amountless
/// posting and for one with no lot.
fn written_amounts(posting: &Posting) -> Option<&[Amount]> {
    if posting.generated.is_some() || posting.elided {
        return None;
    }
    match posting.lot.as_deref() {
        Some(lot) if !lot.written.is_empty() => Some(&lot.written),
        Some(_) => None,
        None => posting
            .amounts
            .iter()
            .any(|amount| amount.lot.is_some())
            .then_some(posting.amounts.as_slice()),
    }
}

/// The domain's `TxnStatus` spelling.
fn status_code(status: Status) -> &'static str {
    match status {
        Status::Unmarked => "unmarked",
        Status::Pending => "pending",
        Status::Cleared => "cleared",
    }
}

/// The lowercase search text a free-text filter matches against (the SPA's
/// `buildHaystack`): description, code, comment, then per posting its account,
/// comment, and each amount formatted for display plus its commodity — the
/// empty parts dropped, the rest joined by newlines.
///
/// The amount is rendered with [`format_amount`], the B2 port of the SPA's
/// formatter, so a query typed off the screen (`1,500.00`) finds the row it was
/// read from.
#[must_use]
pub fn haystack(txn: &Transaction, declared: &DeclaredStyles) -> String {
    // Non-empty parts joined by newlines, written straight into one buffer:
    // only the rendered amounts are fresh strings.
    let mut text = String::new();
    let mut push = |part: &str| {
        if part.is_empty() {
            return;
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(part);
    };
    push(&txn.description);
    push(&txn.code);
    push(js_trim_end(&txn.comment));
    for posting in &txn.postings {
        push(&posting.account.0);
        push(js_trim_end(&posting.comment));
        for amount in &posting.amounts {
            let style = declared.display_style(amount);
            let shown = format_amount(
                &amount.commodity.0,
                amount.quantity,
                &style,
                MAX_DISPLAY_DECIMALS,
            );
            // A grouped amount is also findable as typed without separators:
            // `2500` finds the `$2,500.00` on screen.
            let plain = style.digit_groups.is_some().then(|| {
                let plain = AmountStyle {
                    digit_groups: None,
                    ..style
                };
                format_amount(
                    &amount.commodity.0,
                    amount.quantity,
                    &plain,
                    MAX_DISPLAY_DECIMALS,
                )
            });
            push(&shown);
            if let Some(plain) = plain.filter(|plain| *plain != shown) {
                push(&plain);
            }
            push(&amount.commodity.0);
        }
    }
    text.to_lowercase()
}

// ---------------------------------------------------------------------------
// Transfer rows
// ---------------------------------------------------------------------------

/// One end of a [`Transfer`]: its transaction and the real account on its
/// side of the clearing account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferEnd {
    /// The half's position in `journal.transactions`.
    pub position: u32,
    /// The half's real (non-clearing) account, when it has one.
    pub account: Option<String>,
    /// Its short label (the last segment, or the full name when both ends'
    /// last segments collide — [`matching::AccountLabels`]).
    pub label: Option<String>,
}

/// A valid link shown as ONE journal row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transfer {
    /// The `match` id.
    pub id: String,
    /// The two halves' positions, earliest `(date, tindex)` first.
    pub halves: [u32; 2],
    /// The source: the half whose real posting is negative.
    pub from: TransferEnd,
    /// The destination.
    pub to: TransferEnd,
}

impl Transfer {
    /// The other half's position.
    #[must_use]
    pub fn partner(&self, position: u32) -> u32 {
        if self.halves[0] == position {
            self.halves[1]
        } else {
            self.halves[0]
        }
    }
}

/// Every valid transfer link in a journal, as the journal rows see them.
/// Settlement links are left out: an invoice and its payment stay
/// two ordinary rows.
///
/// - A pair **collapses** into one transfer row when neither of its
///   transactions is in another valid link. A group of three or more
///   postings never collapses; its transactions are only linked. A transaction in two links (a
///   transfer and a fee through the same clearing account) cannot collapse
///   into either without hiding the other, so it and its partners stay
///   ordinary rows ([`Self::is_linked`] still marks them for the ⇄ icon).
/// - The row sits at the **earliest half the filter keeps**
///   ([`Self::collapse`]).
/// - Its search text is **both halves'** ([`Self::join_haystacks`]).
#[derive(Debug, Default)]
pub struct Transfers {
    pairs: Vec<Transfer>,
    /// Each collapsing half's position → its pair in `pairs`.
    by_position: HashMap<u32, usize>,
    /// Every position with a half in any valid link.
    linked: HashSet<u32>,
}

impl Transfers {
    /// The links in `journal` ([`matching::links`]).
    #[must_use]
    pub fn of(journal: &Journal) -> Self {
        let index = matching::links(journal);
        if index.pairs().is_empty() && index.groups().is_empty() {
            return Self::default();
        }
        let clearing = matching::clearing_accounts(journal);
        let labels = matching::AccountLabels::of(journal);
        let position = |at: PostingRef| u32::try_from(at.position).unwrap_or(u32::MAX);
        let mut transfers = Self::default();
        // A group of three or more never collapses: its rows carry ⇄,
        // and a pair sharing a transaction with it stays expanded too
        // (`link_count`).
        // A settlement link (an invoice and its payment) is
        // not a transfer: its rows stay two rows, without the ⇄ mark.
        transfers.linked.extend(
            index
                .groups()
                .iter()
                .filter(|(id, _)| !index.is_settlement(id))
                .flat_map(|(_, members)| members)
                .map(|at| position(*at)),
        );
        for (id, (a, b)) in index.pairs() {
            if index.is_settlement(id) {
                continue;
            }
            transfers.linked.extend([position(*a), position(*b)]);
            if index.link_count(a.position) != 1 || index.link_count(b.position) != 1 {
                continue;
            }
            let key = |at: PostingRef| {
                let txn = &journal.transactions[at.position];
                (txn.date.as_str(), txn.index.0)
            };
            let halves = if key(*a) <= key(*b) {
                [position(*a), position(*b)]
            } else {
                [position(*b), position(*a)]
            };
            let [from, to] = matching::direction(journal, *a, *b);
            let accounts = [from, to].map(|at| matching::real_account(journal, &clearing, at));
            let [from_label, to_label] = labels.pair(accounts[0], accounts[1]);
            let at = transfers.pairs.len();
            transfers.by_position.extend(halves.map(|half| (half, at)));
            transfers.pairs.push(Transfer {
                id: id.clone(),
                halves,
                from: TransferEnd {
                    position: position(from),
                    account: accounts[0].map(str::to_string),
                    label: from_label,
                },
                to: TransferEnd {
                    position: position(to),
                    account: accounts[1].map(str::to_string),
                    label: to_label,
                },
            });
        }
        transfers
    }

    /// Whether no pair collapses.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    /// The collapsing pair the transaction at `position` is a half of.
    #[must_use]
    pub fn get(&self, position: u32) -> Option<&Transfer> {
        self.by_position.get(&position).map(|&at| &self.pairs[at])
    }

    /// Whether the transaction at `position` has a half in any valid link,
    /// collapsing or not: the row's ⇄ icon.
    #[must_use]
    pub fn is_linked(&self, position: u32) -> bool {
        self.linked.contains(&position)
    }

    /// The rows of `filtered` (positions in display order): every position,
    /// except that a collapsing pair with BOTH halves kept shows once, at its
    /// earliest half. A pair with one half kept shows at that half (the
    /// partial-filter case), so it is still a transfer row.
    #[must_use]
    pub fn collapse(&self, filtered: &[u32]) -> Vec<u32> {
        if self.is_empty() {
            return filtered.to_vec();
        }
        let kept: HashSet<u32> = filtered
            .iter()
            .copied()
            .filter(|position| self.by_position.contains_key(position))
            .collect();
        filtered
            .iter()
            .copied()
            .filter(|&position| {
                self.get(position).is_none_or(|transfer| {
                    transfer.halves[0] == position || !kept.contains(&transfer.partner(position))
                })
            })
            .collect()
    }

    /// Give each collapsing half the search text of both halves (its own
    /// first), so a query on either description finds the transfer row.
    /// `haystacks` is indexed by position.
    pub fn join_haystacks(&self, haystacks: &mut [Box<str>]) {
        for transfer in &self.pairs {
            let [a, b] = transfer.halves.map(|half| half as usize);
            let (Some(first), Some(second)) = (haystacks.get(a), haystacks.get(b)) else {
                continue;
            };
            let joined_a = format!("{first}\n{second}").into_boxed_str();
            let joined_b = format!("{second}\n{first}").into_boxed_str();
            haystacks[a] = joined_a;
            haystacks[b] = joined_b;
        }
    }
}

// ---------------------------------------------------------------------------
// Recognition rows
// ---------------------------------------------------------------------------

/// How the journal shows posted recognition entries (`?recognition=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RecognitionMode {
    /// A month's entries collapse into one group row (the default).
    #[default]
    Group,
    /// The entries are left out of the rows. They still count in every total.
    Hide,
    /// Every entry is its own row.
    Show,
}

/// One month's posted recognition entries as a single row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecognitionGroup {
    /// `YYYY-MM`.
    pub month: String,
    /// The position the row sits at: its latest-dated member.
    pub anchor: u32,
    /// Every member the filter kept, in display order.
    pub members: Vec<u32>,
    /// What the members recognize, per commodity: the sum of their debit
    /// sides.
    pub totals: BTreeMap<String, Dec>,
    /// Whether the members are listed under it.
    pub expanded: bool,
}

/// One row of the journal list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowSlot {
    /// A transaction, by position.
    Txn(u32),
    /// A month of recognition entries.
    Group(RecognitionGroup),
}

/// The rows of a filter result under a [`RecognitionMode`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupedRows {
    /// The rows, in display order.
    pub slots: Vec<RowSlot>,
    /// How many entries [`RecognitionMode::Hide`] left out (the footer's
    /// "incl. N hidden recognition entries").
    pub hidden: usize,
}

/// Which transactions are posted recognition entries, and their months —
/// built once per snapshot, like [`Transfers`]. Dense, per position, so
/// grouping a filter result is one array read per row.
#[derive(Debug, Clone, Default)]
pub struct RecognitionRows {
    /// Position → its month's index in `months`, or [`NOT_A_MEMBER`].
    month_at: Vec<u32>,
    /// Position → its rank by `(date, tindex)` among the members: the
    /// latest member of a month has the highest.
    rank_at: Vec<u32>,
    /// `YYYY-MM`, in first-seen order.
    months: Vec<String>,
    /// Position → what the member recognizes (its debit side), when that is
    /// one commodity: `(index in commodities, sum)`. `None` sends the group
    /// total back to the journal for that member.
    debit_at: Vec<Option<(u32, Dec)>>,
    /// The commodities of `debit_at`.
    commodities: Vec<String>,
}

const NOT_A_MEMBER: u32 = u32::MAX;

impl RecognitionRows {
    /// The posted entries of `journal` (any transaction carrying both
    /// `recognition:` and `recognized:`).
    #[must_use]
    pub fn of(journal: &Journal) -> Self {
        let count = journal.transactions.len();
        let mut rows = Self {
            month_at: vec![NOT_A_MEMBER; count],
            rank_at: vec![0; count],
            months: Vec::new(),
            debit_at: vec![None; count],
            commodities: Vec::new(),
        };
        let mut month_index: HashMap<&str, u32> = HashMap::new();
        let mut members: Vec<(&str, u32, usize)> = Vec::new();
        for (position, txn) in journal.transactions.iter().enumerate() {
            if !crate::accrual::is_posted_entry(txn) {
                continue;
            }
            let Some(month) = txn.date.get(..7) else {
                continue;
            };
            let next = u32::try_from(rows.months.len()).unwrap_or(NOT_A_MEMBER);
            let at = *month_index.entry(month).or_insert_with(|| {
                rows.months.push(month.to_string());
                next
            });
            rows.month_at[position] = at;
            members.push((txn.date.as_str(), txn.index.0, position));
            let totals = debit_totals(journal, &[u32::try_from(position).unwrap_or(u32::MAX)]);
            if let [(commodity, sum)] = totals.into_iter().collect::<Vec<_>>().as_slice() {
                let at = match rows.commodities.iter().position(|c| c == commodity) {
                    Some(at) => at,
                    None => {
                        rows.commodities.push(commodity.clone());
                        rows.commodities.len() - 1
                    }
                };
                rows.debit_at[position] = Some((u32::try_from(at).unwrap_or(u32::MAX), *sum));
            }
        }
        members.sort_unstable();
        for (rank, (_, _, position)) in members.into_iter().enumerate() {
            rows.rank_at[position] = u32::try_from(rank).unwrap_or(u32::MAX);
        }
        rows
    }

    /// Whether the journal has no posted entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.months.is_empty()
    }

    /// Whether the transaction at `position` is a posted entry.
    #[must_use]
    pub fn is_member(&self, position: u32) -> bool {
        self.month(position).is_some()
    }

    fn month(&self, position: u32) -> Option<usize> {
        self.month_at
            .get(position as usize)
            .filter(|at| **at != NOT_A_MEMBER)
            .map(|at| *at as usize)
    }

    /// The rows of `rows` (positions in display order) under `mode`. A month
    /// with at least two kept entries becomes one group row at its latest
    /// member; `expanded` months list their members right under it.
    #[must_use]
    pub fn group(
        &self,
        journal: &Journal,
        rows: &[u32],
        mode: RecognitionMode,
        expanded: &HashSet<String>,
    ) -> GroupedRows {
        let plain = |rows: &mut dyn Iterator<Item = u32>| rows.map(RowSlot::Txn).collect();
        match mode {
            _ if self.is_empty() => GroupedRows {
                slots: plain(&mut rows.iter().copied()),
                hidden: 0,
            },
            RecognitionMode::Show => GroupedRows {
                slots: plain(&mut rows.iter().copied()),
                hidden: 0,
            },
            RecognitionMode::Hide => {
                let kept: Vec<RowSlot> =
                    plain(&mut rows.iter().copied().filter(|p| !self.is_member(*p)));
                GroupedRows {
                    hidden: rows.len() - kept.len(),
                    slots: kept,
                }
            }
            RecognitionMode::Group => self.grouped(journal, rows, expanded),
        }
    }

    fn grouped(&self, journal: &Journal, rows: &[u32], expanded: &HashSet<String>) -> GroupedRows {
        // Per month: how many members the filter kept, and the latest one.
        // Per month: its kept members in display order, and the latest one.
        let mut members: Vec<Vec<u32>> = vec![Vec::new(); self.months.len()];
        let mut anchor: Vec<Option<(u32, u32)>> = vec![None; self.months.len()];
        for &position in rows {
            if let Some(month) = self.month(position) {
                members[month].push(position);
                let rank = self.rank_at[position as usize];
                if anchor[month].is_none_or(|(best, _)| rank > best) {
                    anchor[month] = Some((rank, position));
                }
            }
        }
        let count: Vec<usize> = members.iter().map(Vec::len).collect();
        let mut slots = Vec::with_capacity(rows.len());
        for &position in rows {
            let Some(month) = self.month(position).filter(|m| count[*m] >= 2) else {
                slots.push(RowSlot::Txn(position));
                continue;
            };
            if anchor[month].map(|(_, at)| at) != Some(position) {
                continue;
            }
            let name = &self.months[month];
            let open = expanded.contains(name);
            slots.push(RowSlot::Group(RecognitionGroup {
                month: name.clone(),
                anchor: position,
                members: members[month].clone(),
                totals: self.totals(journal, &members[month]),
                expanded: open,
            }));
            if open {
                slots.extend(members[month].iter().copied().map(RowSlot::Txn));
            }
        }
        GroupedRows { slots, hidden: 0 }
    }

    /// [`debit_totals`] of `members`, from the precomputed per-member sums.
    fn totals(&self, journal: &Journal, members: &[u32]) -> BTreeMap<String, Dec> {
        let mut sums: Vec<Option<Dec>> = vec![None; self.commodities.len()];
        let mut rest: Vec<u32> = Vec::new();
        for &position in members {
            match self.debit_at.get(position as usize).copied().flatten() {
                Some((at, value)) => {
                    let sum = sums[at as usize].get_or_insert(Dec::zero());
                    *sum = sum.add(value).unwrap_or(*sum);
                }
                None => rest.push(position),
            }
        }
        let mut totals = debit_totals(journal, &rest);
        for (at, sum) in sums.into_iter().enumerate() {
            if let Some(sum) = sum {
                let total = totals
                    .entry(self.commodities[at].clone())
                    .or_insert(Dec::zero());
                *total = total.add(sum).unwrap_or(*total);
            }
        }
        totals
    }
}

/// Per commodity, the sum of the positive amounts of `positions`' postings:
/// what a month of recognition entries recognized.
fn debit_totals(journal: &Journal, positions: &[u32]) -> BTreeMap<String, Dec> {
    positions
        .iter()
        .filter_map(|&p| journal.transactions.get(p as usize))
        .flat_map(|txn| &txn.postings)
        .flat_map(|posting| &posting.amounts)
        .filter(|amount| amount.quantity.mantissa > 0)
        // Borrowed keys while summing; one owned key per commodity at the end.
        .fold(BTreeMap::<&str, Dec>::new(), |mut totals, amount| {
            let sum = totals.entry(&amount.commodity.0).or_insert(Dec::zero());
            *sum = sum.add(amount.quantity).unwrap_or(*sum);
            totals
        })
        .into_iter()
        .map(|(commodity, sum)| (commodity.to_string(), sum))
        .collect()
}

#[cfg(test)]
mod haystack_tests {
    use super::*;
    use crate::parse::parse_journal;

    #[test]
    fn an_amount_shows_with_the_commodity_grouping_and_is_found_either_way() {
        let journal = parse_journal(
            concat!(
                "2026-01-01 a\n    x  $300.48\n    cash\n\n",
                "2026-01-02 b\n    x  $2,500.00\n    cash\n\n",
                "2026-01-03 c\n    y  $12345.67\n    cash\n",
            ),
            "t.journal",
        )
        .expect("parses");
        let declared = DeclaredStyles::of(&journal);
        let text = haystack(&journal.transactions[2], &declared);
        assert!(text.contains("$12,345.67"), "{text}");
        assert!(text.contains("$12345.67"), "{text}");
        // Under 1,000 there is nothing to add.
        let small = haystack(&journal.transactions[0], &declared);
        assert_eq!(small.matches("300.48").count(), 2, "{small}");
    }

    #[test]
    fn empty_parts_are_skipped_and_the_rest_joined_by_newlines() {
        let journal = parse_journal(
            "2026-01-01 Shop  ; Note \n    Expenses:Food  $2,500.00\n    Cash\n",
            "t.journal",
        )
        .expect("parses");
        let declared = DeclaredStyles::of(&journal);
        assert_eq!(
            haystack(&journal.transactions[0], &declared),
            "shop\nnote\nexpenses:food\n$2,500.00\n$2500.00\n$\ncash\n$-2,500.00\n$-2500.00\n$"
        );
    }
}

#[cfg(test)]
mod recognition_tests {
    use super::*;
    use crate::parse::parse_journal;

    const TEXT: &str = "\
2026-11-01 Rent
    expenses:rent  $10
    assets:bank

2026-11-17 X Recognized  ; recognition: aaa111, recognized: 2026-11-17
    liabilities:deferred  $100
    revenue:sales  $-100

2026-11-20 Y Recognized  ; recognition: bbb222, recognized: 2026-11-20
    liabilities:deferred  $50
    revenue:sales  $-50

2026-12-17 X Recognized  ; recognition: aaa111, recognized: 2026-12-17
    liabilities:deferred  $100
    revenue:sales  $-100
";

    fn setup() -> (Journal, RecognitionRows, Vec<u32>) {
        let journal = parse_journal(TEXT, "inline.journal").expect("parses");
        let rows = RecognitionRows::of(&journal);
        // Newest first, as the journal displays.
        (journal, rows, vec![3, 2, 1, 0])
    }

    #[test]
    fn a_month_with_two_entries_collapses_at_its_latest_member() {
        let (journal, rows, order) = setup();
        let grouped = rows.group(&journal, &order, RecognitionMode::Group, &HashSet::new());
        assert_eq!(grouped.slots.len(), 3);
        assert_eq!(grouped.slots[0], RowSlot::Txn(3));
        let RowSlot::Group(group) = &grouped.slots[1] else {
            panic!("a group row: {grouped:?}");
        };
        assert_eq!(
            (group.month.as_str(), group.anchor, group.members.clone()),
            ("2026-11", 2, vec![2, 1])
        );
        assert_eq!(group.totals["$"], Dec::new(150, 0));
        assert_eq!(grouped.slots[2], RowSlot::Txn(0));
    }

    #[test]
    fn expanded_months_list_members_and_hide_counts_them() {
        let (journal, rows, order) = setup();
        let open: HashSet<String> = ["2026-11".to_string()].into();
        let grouped = rows.group(&journal, &order, RecognitionMode::Group, &open);
        assert_eq!(grouped.slots.len(), 5);
        assert_eq!(grouped.slots[2..4], [RowSlot::Txn(2), RowSlot::Txn(1)]);
        let hidden = rows.group(&journal, &order, RecognitionMode::Hide, &HashSet::new());
        assert_eq!(hidden.slots, vec![RowSlot::Txn(0)]);
        assert_eq!(hidden.hidden, 3);
        let shown = rows.group(&journal, &order, RecognitionMode::Show, &HashSet::new());
        assert_eq!(shown.slots.len(), 4);
    }

    // `RecognitionRows` as first written: the oracle for the dense one.
    // Which transactions are posted recognition entries, and their months —
    // built once per snapshot, like [`Transfers`].
    #[derive(Debug, Clone, Default)]
    pub struct ReferenceRows {
        /// Position → (month, date, tindex).
        members: HashMap<u32, (String, String, u32)>,
    }

    impl ReferenceRows {
        /// The posted entries of `journal` (any transaction carrying both
        /// `recognition:` and `recognized:`).
        #[must_use]
        pub fn of(journal: &Journal) -> Self {
            Self {
                members: journal
                    .transactions
                    .iter()
                    .enumerate()
                    .filter(|(_, txn)| crate::accrual::is_posted_entry(txn))
                    .filter_map(|(position, txn)| {
                        let position = u32::try_from(position).ok()?;
                        let month = txn.date.get(..7)?.to_string();
                        Some((position, (month, txn.date.clone(), txn.index.0)))
                    })
                    .collect(),
            }
        }

        /// Whether the journal has no posted entries.
        #[must_use]
        pub fn is_empty(&self) -> bool {
            self.members.is_empty()
        }

        /// Whether the transaction at `position` is a posted entry.
        #[must_use]
        pub fn is_member(&self, position: u32) -> bool {
            self.members.contains_key(&position)
        }

        /// The rows of `rows` (positions in display order) under `mode`. A month
        /// with at least two kept entries becomes one group row at its latest
        /// member; `expanded` months list their members right under it.
        #[must_use]
        pub fn group(
            &self,
            journal: &Journal,
            rows: &[u32],
            mode: RecognitionMode,
            expanded: &HashSet<String>,
        ) -> GroupedRows {
            let plain = |rows: &mut dyn Iterator<Item = u32>| rows.map(RowSlot::Txn).collect();
            match mode {
                _ if self.is_empty() => GroupedRows {
                    slots: plain(&mut rows.iter().copied()),
                    hidden: 0,
                },
                RecognitionMode::Show => GroupedRows {
                    slots: plain(&mut rows.iter().copied()),
                    hidden: 0,
                },
                RecognitionMode::Hide => {
                    let kept: Vec<RowSlot> =
                        plain(&mut rows.iter().copied().filter(|p| !self.is_member(*p)));
                    GroupedRows {
                        hidden: rows.len() - kept.len(),
                        slots: kept,
                    }
                }
                RecognitionMode::Group => self.grouped(journal, rows, expanded),
            }
        }

        fn grouped(
            &self,
            journal: &Journal,
            rows: &[u32],
            expanded: &HashSet<String>,
        ) -> GroupedRows {
            let mut months: HashMap<&str, Vec<u32>> = HashMap::new();
            for &position in rows {
                if let Some((month, _, _)) = self.members.get(&position) {
                    months.entry(month.as_str()).or_default().push(position);
                }
            }
            months.retain(|_, members| members.len() >= 2);
            let anchor_of = |members: &[u32]| {
                members.iter().copied().max_by_key(|p| {
                    self.members
                        .get(p)
                        .map(|(_, date, index)| (date.clone(), *index))
                })
            };
            let anchors: HashMap<u32, &str> = months
                .iter()
                .filter_map(|(month, members)| anchor_of(members).map(|anchor| (anchor, *month)))
                .collect();
            let mut slots = Vec::with_capacity(rows.len());
            for &position in rows {
                let Some((month, _, _)) = self.members.get(&position) else {
                    slots.push(RowSlot::Txn(position));
                    continue;
                };
                let Some(members) = months.get(month.as_str()) else {
                    slots.push(RowSlot::Txn(position));
                    continue;
                };
                if anchors.get(&position) != Some(&month.as_str()) {
                    continue;
                }
                let open = expanded.contains(month);
                slots.push(RowSlot::Group(RecognitionGroup {
                    month: month.clone(),
                    anchor: position,
                    members: members.clone(),
                    totals: debit_totals(journal, members),
                    expanded: open,
                }));
                if open {
                    slots.extend(members.iter().copied().map(RowSlot::Txn));
                }
            }
            GroupedRows { slots, hidden: 0 }
        }
    }

    fn fixture() -> &'static Journal {
        &crate::accrual::test_fixture().0
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(crate::accrual::test_cases(64)))]

        /// The dense grouping gives exactly the original's rows for any
        /// filter result (subset, order), mode and expanded months.
        #[test]
        fn grouping_matches_the_reference(
            keep in proptest::collection::vec(proptest::prelude::any::<bool>(), 120),
            reverse in proptest::prelude::any::<bool>(),
            mode in 0_u8..3,
            open in proptest::collection::vec(0_usize..16, 0..4),
        ) {
            let journal = fixture();
            let mut order: Vec<u32> = (0..u32::try_from(journal.transactions.len()).expect("fits"))
                .filter(|p| keep[*p as usize % keep.len()])
                .collect();
            if reverse {
                order.reverse();
            }
            let mode = [RecognitionMode::Group, RecognitionMode::Hide, RecognitionMode::Show][mode as usize];
            let months: Vec<String> = journal.transactions.iter().map(|t| t.date[..7].to_string()).collect();
            let expanded: HashSet<String> = open.into_iter().filter_map(|i| months.get(i * 7).cloned()).collect();
            let ours = RecognitionRows::of(journal).group(journal, &order, mode, &expanded);
            let theirs = ReferenceRows::of(journal).group(journal, &order, mode, &expanded);
            proptest::prop_assert_eq!(ours, theirs);
        }
    }
}
