//! hledger-1.52-compatible JSON serialization.
//!
//! These serde structs mirror the shape emitted by `hledger-web`'s
//! `/transactions` endpoint. The model → wire mapping lives here so the domain
//! model in [`crate::model`] can stay serde-free. Field names match hledger
//! exactly (camelCase ones via `#[serde(rename = ...)]`).

use crate::holdings::{
    HOLDINGS_TAG, HoldingsScope, ScopeMode, VALUATION_TAG, WarningKind, compute_holdings,
    parse_holdings_tag, parse_valuation_tag,
};
use crate::journal_meta;
use crate::model::{
    AccountDeclaration, AccountName, Amount, AmountStyle, Commodity, CommoditySide, CostKind,
    FindingKind, Generated, Journal, Posting, PostingType, SourcePos, Status, Transaction,
};
use crate::reports::account_class::account_classes_among;
use crate::reports::account_types::{
    declared_descendant_types, infer_account_type, resolve_account_type, root_type,
};
use crate::reports::{
    ACCOUNT_TYPE_TAG, AccountClass, AccountType, AccountTypes, BS_GROUP_TAG, BS_TERM_TAG, BsTerm,
    CF_GROUP_TAG, CF_SECTION_TAG, IS_GROUP_TAG, IS_SECTION_TAG, KPI_TAG, KpiRole, Money,
    account_decls, declared_kpi_roles, declared_types, expected_type, kpi_resolver,
    parse_account_type_tag, parse_bs_term_tag, parse_cf_section_tag, parse_is_section_tag,
    parse_kpi_tag,
};
use crate::title::{journal_title, main_file_name};
use crate::view::suppress::Suppression;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The hledger version Ledgeline emulates on the wire (served at `/version`).
pub const HLEDGER_VERSION: &str = "1.52";

/// Synthetic tree root account name (hledger's `/accounts` root node).
const ACCOUNT_ROOT: &str = "root";

/// The single, all-time period key hledger uses when no report interval is set.
const ALL_TIME_PERIOD: &str = "0000-01-01";

/// A serialized transaction (`Transaction` JSON object).
#[derive(Debug, Serialize)]
pub struct WireTransaction {
    tindex: u32,
    tdate: String,
    tdate2: Option<String>,
    tstatus: &'static str,
    tcode: String,
    tdescription: String,
    tcomment: String,
    tprecedingcomment: String,
    ttags: Vec<(String, String)>,
    tpostings: Vec<WirePosting>,
    tsourcepos: [WirePos; 2],
}

/// A serialized posting.
#[derive(Debug, Serialize)]
pub struct WirePosting {
    paccount: String,
    pamount: Vec<WireAmount>,
    pbalanceassertion: Option<WireBalanceAssertion>,
    pcomment: String,
    pdate: Option<String>,
    pdate2: Option<String>,
    poriginal: Option<()>,
    pstatus: &'static str,
    ptags: Vec<(String, String)>,
    ptransaction_: String,
    /// hledger 1.52's name for the posting type; kept for the 1.52-shaped
    /// wire.
    ptype: &'static str,
    /// hledger 2's name for the same field (`RealPosting` for a regular
    /// posting), served alongside `ptype`.
    preal: &'static str,
}

/// A serialized single-commodity amount.
#[derive(Debug, Serialize)]
pub struct WireAmount {
    acommodity: String,
    acost: Option<WireCost>,
    acostbasis: Option<WireCostBasis>,
    aquantity: WireQuantity,
    astyle: WireStyle,
}

/// A serialized lot cost basis (hledger 2's `acostbasis`): every part null
/// when not written, as hledger 2 prints them.
#[derive(Debug, Serialize)]
pub struct WireCostBasis {
    #[serde(rename = "cbCost")]
    cb_cost: Option<Box<WireAmount>>,
    #[serde(rename = "cbDate")]
    cb_date: Option<String>,
    #[serde(rename = "cbLabel")]
    cb_label: Option<String>,
}

/// A serialized cost (`{contents, tag}`).
#[derive(Debug, Serialize)]
pub struct WireCost {
    contents: Box<WireAmount>,
    tag: &'static str,
}

/// A serialized exact quantity.
#[derive(Debug, Serialize)]
pub struct WireQuantity {
    #[serde(rename = "decimalMantissa")]
    decimal_mantissa: i128,
    #[serde(rename = "decimalPlaces")]
    decimal_places: u32,
    #[serde(rename = "floatingPoint")]
    floating_point: f64,
}

/// The most places hledger's JSON gives a quantity (observed): more are
/// rounded half to even.
const JSON_MAX_PLACES: u32 = 10;

impl WireQuantity {
    /// `quantity` as hledger's JSON encodes it: at most ten places. Only a
    /// computed quantity (a lot's averaged or derived cost, a gain) has more;
    /// the parser keeps at most ten.
    fn of(quantity: crate::decimal::Dec) -> Self {
        let quantity = if quantity.places > JSON_MAX_PLACES {
            quantity.rounded_even(JSON_MAX_PLACES)
        } else {
            quantity
        };
        Self {
            decimal_mantissa: quantity.mantissa,
            decimal_places: quantity.places,
            floating_point: quantity.floating_point(),
        }
    }
}

/// A serialized amount style.
#[derive(Debug, Serialize)]
pub struct WireStyle {
    ascommodityside: &'static str,
    ascommodityspaced: bool,
    asdecimalmark: Option<String>,
    asdigitgroups: Option<(String, Vec<u8>)>,
    asprecision: u32,
    asrounding: &'static str,
}

/// A serialized balance assertion.
#[derive(Debug, Serialize)]
pub struct WireBalanceAssertion {
    baamount: WireAmount,
    bainclusive: bool,
    batotal: bool,
    baposition: WirePos,
}

/// A serialized source position (used by both `tsourcepos` and `baposition`).
#[derive(Debug, Serialize)]
pub struct WirePos {
    #[serde(rename = "sourceColumn")]
    source_column: u32,
    #[serde(rename = "sourceLine")]
    source_line: u32,
    #[serde(rename = "sourceName")]
    source_name: String,
}

/// Serialize a journal's transactions to the hledger wire representation.
#[must_use]
pub fn journal_to_transactions(journal: &Journal) -> Vec<WireTransaction> {
    let account_tags = account_tag_map(&journal.accounts);
    let commodity_tags = commodity_tag_map(&journal.commodity_tags);

    let source_names = SourceNames::new(journal);

    journal
        .transactions
        .iter()
        .map(|transaction| {
            transaction_to_wire(transaction, &account_tags, &commodity_tags, &source_names)
        })
        .collect()
}

/// A journal's transactions as typed `print -O json` values
/// ([`crate::hledger::json::Transaction`]): what [`journal_to_transactions`]
/// serves, the same tags, costs and postings, built without a JSON round trip.
#[must_use]
pub fn journal_to_print(journal: &Journal) -> Vec<crate::hledger::json::Transaction> {
    transactions_to_print(journal, &journal.transactions)
}

/// [`journal_to_print`] of `transactions`, read from (or made from) those of
/// `journal`, whose declarations they inherit tags by.
pub(crate) fn transactions_to_print(
    journal: &Journal,
    transactions: &[Transaction],
) -> Vec<crate::hledger::json::Transaction> {
    use crate::hledger::json;
    let (account_tags, commodity_tags) = inherited_tag_maps(journal);
    let status = |status: Status| match status {
        Status::Unmarked => json::Status::Unmarked,
        Status::Pending => json::Status::Pending,
        Status::Cleared => json::Status::Cleared,
    };
    transactions
        .iter()
        .map(|txn| json::Transaction {
            index: u64::from(txn.index.0),
            date: txn.date.clone(),
            date2: txn.date2.clone(),
            status: status(txn.status),
            code: txn.code.clone(),
            description: txn.description.clone(),
            comment: txn.comment.clone(),
            tags: txn.tags.clone(),
            postings: txn
                .postings
                .iter()
                .filter(|posting| !crate::lots::is_assertion_carrier(posting))
                .map(|posting| json::Posting {
                    account: posting.account.0.clone(),
                    amount: posting.amounts.iter().map(amount_to_json).collect(),
                    status: status(posting.status),
                    kind: match posting.ptype {
                        PostingType::Regular => json::PostingKind::Real,
                        PostingType::Virtual => json::PostingKind::Virtual,
                        PostingType::BalancedVirtual => json::PostingKind::BalancedVirtual,
                    },
                    tags: posting_tags_with(
                        posting,
                        &account_tags,
                        &commodity_tags,
                        lot_hidden_tags(posting),
                    ),
                    comment: posting.comment.clone(),
                    balance_assertion: posting.balance_assertion.as_ref().map(|assertion| {
                        json::BalanceAssertion {
                            amount: amount_to_json(&assertion.amount),
                            inclusive: assertion.inclusive,
                            total: assertion.total,
                        }
                    }),
                })
                .collect(),
        })
        .collect()
}

/// One amount as [`journal_to_print`] gives it; a `@@` total is negated on a
/// negative amount, as in hledger's JSON ([`cost_to_wire`]).
fn amount_to_json(amount: &Amount) -> crate::hledger::json::Amount {
    use crate::hledger::json;
    let plain = |amount: &Amount| json::Amount {
        commodity: amount.commodity.0.clone(),
        quantity: amount.quantity,
        style: Some(amount.style.clone()),
        cost: None,
    };
    json::Amount {
        cost: amount.cost.as_deref().map(|cost| {
            let mut total = plain(&cost.amount);
            total.quantity = amount.json_cost_quantity(cost);
            Box::new(json::Cost {
                kind: cost.kind,
                amount: total,
            })
        }),
        ..plain(amount)
    }
}

/// Serialize a journal's transactions to a `serde_json::Value` array.
///
/// # Errors
/// Returns any error from `serde_json` while building the value (none is
/// expected for finite, well-formed input).
pub fn journal_to_value(journal: &Journal) -> Result<serde_json::Value, serde_json::Error> {
    serde_json::to_value(journal_to_transactions(journal))
}

fn transaction_to_wire(
    transaction: &Transaction,
    account_tags: &HashMap<&str, &[(String, String)]>,
    commodity_tags: &HashMap<&str, &[(String, String)]>,
    source_names: &SourceNames,
) -> WireTransaction {
    let tindex = transaction.index.0;
    // A transaction's span and its postings' assertion positions are lines of
    // the file it was parsed from, which for an `include` is not the main one.
    let source_name = source_names.of(&transaction.source_file);
    WireTransaction {
        tindex,
        tdate: transaction.date.clone(),
        tdate2: transaction.date2.clone(),
        tstatus: status_str(transaction.status),
        tcode: transaction.code.clone(),
        tdescription: transaction.description.clone(),
        tcomment: transaction.comment.clone(),
        tprecedingcomment: transaction.preceding_comment.clone(),
        ttags: transaction.tags.clone(),
        tpostings: transaction
            .postings
            .iter()
            .filter(|posting| !crate::lots::is_assertion_carrier(posting))
            .map(|posting| {
                posting_to_wire(posting, tindex, account_tags, commodity_tags, &source_name)
            })
            .collect(),
        tsourcepos: [
            pos_to_wire(transaction.source_span.0, &source_name),
            pos_to_wire(transaction.source_span.1, &source_name),
        ],
    }
}

fn posting_to_wire(
    posting: &Posting,
    tindex: u32,
    account_tags: &HashMap<&str, &[(String, String)]>,
    commodity_tags: &HashMap<&str, &[(String, String)]>,
    source_name: &str,
) -> WirePosting {
    WirePosting {
        paccount: posting.account.0.clone(),
        pamount: posting.amounts.iter().map(amount_to_wire).collect(),
        pbalanceassertion: posting.balance_assertion.as_ref().map(|assertion| {
            WireBalanceAssertion {
                baamount: amount_to_wire(&assertion.amount),
                bainclusive: assertion.inclusive,
                batotal: assertion.total,
                baposition: pos_to_wire(assertion.position, source_name),
            }
        }),
        pcomment: posting.comment.clone(),
        pdate: posting.date.clone(),
        pdate2: posting.date2.clone(),
        // hledger's own JSON leaves this null for a balancer-inferred amount
        // too (checked against `hledger print -O json`, 1.52), so the
        // hledger-shaped wire does as well. Elision reaches the SPA on the
        // native row instead (`view::rows`, `Posting::elided`).
        poriginal: None,
        pstatus: status_str(posting.status),
        ptags: posting_tags_with(
            posting,
            account_tags,
            commodity_tags,
            lot_hidden_tags(posting),
        ),
        ptransaction_: tindex.to_string(),
        ptype: ptype_str(posting.ptype),
        preal: preal_str(posting.ptype),
    }
}

fn ptype_str(ptype: PostingType) -> &'static str {
    match ptype {
        PostingType::Regular => "RegularPosting",
        PostingType::Virtual => "VirtualPosting",
        PostingType::BalancedVirtual => "BalancedVirtualPosting",
    }
}

/// hledger 2's `preal` spelling of [`ptype_str`].
fn preal_str(ptype: PostingType) -> &'static str {
    match ptype {
        PostingType::Regular => "RealPosting",
        PostingType::Virtual => "VirtualPosting",
        PostingType::BalancedVirtual => "BalancedVirtualPosting",
    }
}

fn amount_to_wire(amount: &Amount) -> WireAmount {
    WireAmount {
        acommodity: amount.commodity.0.clone(),
        // The `@`/`@@` as written, or as hledger 2's lot tracking inferred it
        // (`crate::lots` puts an acquisition's basis there, as hledger does;
        // a lot transfer has none).
        acost: amount.cost.as_deref().map(|cost| WireCost {
            contents: Box::new(cost_to_wire(amount, cost)),
            tag: match cost.kind {
                CostKind::Unit => "UnitCost",
                CostKind::Total => "TotalCost",
            },
        }),
        acostbasis: amount.lot.as_deref().map(|lot| WireCostBasis {
            // The per-unit basis, in the literal's own style (hledger 2 does
            // not restyle it to the commodity's canonical one).
            cb_cost: lot.cost.as_ref().map(|cost| {
                Box::new(WireAmount {
                    astyle: style_to_wire(&cost.basis_literal_style),
                    ..amount_to_wire(&cost.basis)
                })
            }),
            cb_date: lot.date.clone(),
            cb_label: lot.label.clone(),
        }),
        aquantity: WireQuantity::of(amount.quantity),
        astyle: style_to_wire(&amount.style),
    }
}

/// A cost as hledger's JSON shows it: a `@@` total carries the sign of the
/// amount it annotates (`-3 AAPL @@ $600` is `TotalCost $-600`, 1.52 and 2.0
/// alike), where the model keeps its magnitude.
fn cost_to_wire(amount: &Amount, cost: &crate::model::Cost) -> WireAmount {
    let mut wire = amount_to_wire(&cost.amount);
    // A total as hledger holds it: negated on a negative amount
    // ([`crate::model::Amount::signed_total`]); a zero stays `0`.
    if cost.kind == CostKind::Total
        && amount.quantity.mantissa < 0
        && cost.amount.quantity.mantissa != 0
    {
        wire.aquantity.decimal_mantissa = -wire.aquantity.decimal_mantissa;
        wire.aquantity.floating_point = -wire.aquantity.floating_point;
    }
    wire
}

/// Serialize an amount style in hledger's `astyle` shape.
fn style_to_wire(style: &AmountStyle) -> WireStyle {
    WireStyle {
        ascommodityside: match style.side {
            CommoditySide::Left => "L",
            CommoditySide::Right => "R",
        },
        ascommodityspaced: style.spaced,
        asdecimalmark: style.decimal_mark.map(|mark| mark.to_string()),
        asdigitgroups: style
            .digit_groups
            .as_ref()
            .map(|groups| (groups.mark.to_string(), groups.sizes.clone())),
        asprecision: style.precision,
        asrounding: "NoRounding",
    }
}

/// Map each declared account name to its declaration's tag slice, for the
/// account-directive tag inheritance shared by the wire `ptags` computation and
/// the holdings name resolution.
pub fn account_tag_map(accounts: &[AccountDeclaration]) -> HashMap<&str, &[(String, String)]> {
    accounts
        .iter()
        .map(|decl| (decl.name.0.as_str(), decl.tags.as_slice()))
        .collect()
}

/// `commodity` directive tags by commodity symbol, for [`posting_tags`].
pub(crate) fn commodity_tag_map(
    commodity_tags: &[(Commodity, Vec<(String, String)>)],
) -> HashMap<&str, &[(String, String)]> {
    commodity_tags
        .iter()
        .map(|(commodity, tags)| (commodity.0.as_str(), tags.as_slice()))
        .collect()
}

/// Declared tags, by account name or commodity symbol.
pub(crate) type DeclaredTags<'a> = HashMap<&'a str, &'a [(String, String)]>;

/// The account and commodity tags `journal`'s postings inherit from its
/// declarations, for [`posting_tags`] and [`posting_tags_for_query`]: none
/// when each posting already holds its own file's
/// ([`Journal::joined_types`]).
pub(crate) fn inherited_tag_maps(journal: &Journal) -> (DeclaredTags<'_>, DeclaredTags<'_>) {
    if journal.joined_types.is_some() {
        return (HashMap::new(), HashMap::new());
    }
    (
        account_tag_map(&journal.accounts),
        commodity_tag_map(&journal.commodity_tags),
    )
}

/// Each of `journal`'s postings given the tags its declarations add
/// ([`posting_tags`]) as its own, for a journal about to join others. A
/// balance assertion's carrier inherits none.
pub(crate) fn settle_inherited_tags(journal: &mut Journal) {
    let account_tags = account_tag_map(&journal.accounts);
    let commodity_tags = commodity_tag_map(&journal.commodity_tags);
    if account_tags
        .values()
        .chain(commodity_tags.values())
        .all(|tags| tags.is_empty())
    {
        return;
    }
    for posting in journal
        .transactions
        .iter_mut()
        .flat_map(|txn| &mut txn.postings)
        .filter(|posting| !crate::lots::is_assertion_carrier(posting))
    {
        posting.tags = posting_tags(posting, &account_tags, &commodity_tags);
    }
}

/// Every tag a query sees on a posting, in hledger's order: its own, its
/// account's (and ancestors'), the hidden ones lot tracking adds, then its
/// commodities'. Its transaction's tags are not included.
pub(crate) fn posting_tags_for_query(
    posting: &Posting,
    account_tags: &HashMap<&str, &[(String, String)]>,
    commodity_tags: &HashMap<&str, &[(String, String)]>,
) -> Vec<(String, String)> {
    posting_tags_with(
        posting,
        account_tags,
        commodity_tags,
        lot_hidden_tags(posting),
    )
}

/// The declared tags a posting on `account` inherits: the account's own declared
/// tags, then each ancestor's, most-specific first (hledger's account-directive
/// tag inheritance). This is the single implementation of the ancestor walk,
/// shared by [`posting_tags`] and the holdings engine's name resolution.
pub fn inherited_account_tags(
    account: &AccountName,
    account_tags: &HashMap<&str, &[(String, String)]>,
) -> Vec<(String, String)> {
    if account_tags.is_empty() {
        return Vec::new();
    }
    crate::lots::config::self_and_ancestors(&account.0)
        .filter_map(|name| account_tags.get(name).copied())
        .flat_map(|declared| declared.iter().cloned())
        .collect()
}

/// Whether `posting` takes its account's and commodities' tags. A gain posting
/// or a balance assertion's carrier lot tracking generated comes after hledger
/// propagated those, so it carries neither.
fn inherits_tags(posting: &Posting) -> bool {
    !is_generated_gain(posting) && !posting.lot_marks.parent_assertion
}

/// The tags `posting` has from the declarations of its account and the ones
/// above it, nearest first, and then of its commodities.
pub(crate) fn inherited_tags<'a>(
    posting: &'a Posting,
    account_tags: &'a DeclaredTags<'a>,
    commodity_tags: &'a DeclaredTags<'a>,
) -> impl Iterator<Item = &'a (String, String)> {
    inherits_tags(posting)
        .then(|| {
            crate::lots::config::self_and_ancestors(&posting.account.0)
                .filter_map(|name| account_tags.get(name).copied())
                .chain(
                    posting.amounts.iter().filter_map(|amount| {
                        commodity_tags.get(amount.commodity.0.as_str()).copied()
                    }),
                )
                .flatten()
        })
        .into_iter()
        .flatten()
}

/// Compute a posting's `ptags`: its own comment tags first, then account tags
/// inherited from the account and its ancestors (most-specific first),
/// de-duplicated on exact `(key, value)` keeping the first occurrence. Finally,
/// tags from the `commodity` directives of the posting's amounts are appended,
/// but only for names not already present (a posting or account tag of the same
/// name takes precedence, matching hledger).
pub(crate) fn posting_tags(
    posting: &Posting,
    account_tags: &HashMap<&str, &[(String, String)]>,
    commodity_tags: &HashMap<&str, &[(String, String)]>,
) -> Vec<(String, String)> {
    posting_tags_with(posting, account_tags, commodity_tags, Vec::new())
}

/// The hidden tags hledger 2's lot tracking and `--infer-equity` put on a
/// posting (`_generated-posting` on one they generated, then `_ptype` with
/// the posting's classification), which its JSON shows in `ptags`.
fn lot_hidden_tags(posting: &Posting) -> Vec<(String, String)> {
    let mut tags = Vec::new();
    // Tagged before balancing, so first.
    if posting.lot_marks.cost_posting {
        tags.push(("_cost-posting".to_string(), String::new()));
    }
    if posting.lot_marks.conversion_posting {
        tags.push(("_conversion-posting".to_string(), String::new()));
    }
    match posting.generated.as_deref() {
        Some(Generated::Lots) => {
            tags.push(("_generated-posting".to_string(), String::new()));
            if posting.lot_marks.parent_assertion {
                tags.push(("_lot-parent-assertion".to_string(), String::new()));
            } else if !is_generated_gain(posting) {
                tags.push(("_feesplit-posting".to_string(), String::new()));
            }
        }
        Some(Generated::Conversion) => {
            tags.push(("_generated-posting".to_string(), String::new()));
        }
        Some(Generated::Rule(_)) | None => {}
    }
    if let Some(lot) = posting.lot.as_deref() {
        tags.push(("_ptype".to_string(), lot.role.code().to_string()));
    }
    tags
}

/// [`posting_tags`], with `hidden` tags after the posting's and its
/// account's, before the commodity's (hledger's order).
fn posting_tags_with(
    posting: &Posting,
    account_tags: &HashMap<&str, &[(String, String)]>,
    commodity_tags: &HashMap<&str, &[(String, String)]>,
    hidden: Vec<(String, String)>,
) -> Vec<(String, String)> {
    let mut tags: Vec<(String, String)> = posting.tags.clone();
    let inherits = inherits_tags(posting);
    if inherits {
        tags.extend(inherited_account_tags(&posting.account, account_tags));
    }
    tags.extend(hidden);

    // A posting has a handful of tags, so a list is searched faster than a
    // set is built.
    let mut result: Vec<(String, String)> = Vec::with_capacity(tags.len());
    for pair in tags {
        if !result.contains(&pair) {
            result.push(pair);
        }
    }
    if !inherits {
        return result;
    }
    // A commodity's tags follow, each unless the posting already has that
    // exact tag (hledger 1.52 and 2.0 alike: `note: y` on the posting and
    // `note: x` on the commodity both show).
    for amount in &posting.amounts {
        let Some(declared) = commodity_tags.get(amount.commodity.0.as_str()) else {
            continue;
        };
        for pair in declared.iter() {
            if !result.contains(pair) {
                result.push(pair.clone());
            }
        }
    }
    // Lot calculation splits a posting across lots, and prices an in-kind
    // disposal at cost, after hledger propagated the account and commodity
    // tags, so their tags come last.
    if posting.lot_marks.lot_split {
        result.push(("_lotsplit-posting".to_string(), String::new()));
    }
    if posting.lot_marks.atcost_disposal {
        result.push(("_atcost-disposal".to_string(), String::new()));
    }
    result
}

/// A gain posting hledger 2's lot tracking inferred.
fn is_generated_gain(posting: &Posting) -> bool {
    matches!(posting.generated.as_deref(), Some(Generated::Lots))
        && posting
            .lot
            .as_deref()
            .is_some_and(|lot| lot.role == crate::model::LotRole::Gain)
}

/// The `sourceName` to report for a position in a given source file.
///
/// hledger names the file a transaction or directive was actually read from —
/// an `include`d file reports its own path, not the main journal's. The main
/// file keeps [`Journal::source_name`] (the spelling the journal was opened
/// with) rather than its resolved path, so main-file output is unchanged.
struct SourceNames<'a> {
    /// The main journal's name as opened.
    main_name: &'a str,
    /// The main journal's resolved path, as [`Transaction::source_file`] and
    /// [`AccountDeclaration::source_file`] record it.
    main_file: PathBuf,
}

impl<'a> SourceNames<'a> {
    fn new(journal: &'a Journal) -> Self {
        Self {
            main_name: &journal.source_name,
            // The parser records the main file first, under the key every one
            // of its positions carries — no filesystem lookup needed (or
            // possible, for a journal that does not live on one). A journal
            // built in memory has no source files; its positions carry the
            // empty path, which `of` already treats as the main file.
            main_file: journal.source_files.first().cloned().unwrap_or_default(),
        }
    }

    /// The name for `file`. An empty path (a model built in memory rather than
    /// parsed) counts as the main file.
    ///
    /// Keys are under the canonical vault root, and the desktop opens the main
    /// file canonicalized; on Windows both are `\\?\C:\…` verbatim paths.
    /// These are display names, so they go out as `C:\…` (`dunce::simplified`,
    /// the identity elsewhere).
    fn of(&self, file: &Path) -> String {
        let name = if file.as_os_str().is_empty() || file == self.main_file {
            Path::new(self.main_name)
        } else {
            file
        };
        dunce::simplified(name).to_string_lossy().into_owned()
    }
}

fn pos_to_wire(pos: SourcePos, source_name: &str) -> WirePos {
    WirePos {
        source_column: pos.column,
        source_line: pos.line,
        source_name: source_name.to_string(),
    }
}

fn status_str(status: Status) -> &'static str {
    match status {
        Status::Unmarked => "Unmarked",
        Status::Pending => "Pending",
        Status::Cleared => "Cleared",
    }
}

// ===========================================================================
// /api/diagnostics
// ===========================================================================

/// A journal-wide diagnostic, shaped to drop straight into the SPA's existing
/// `Problem` type (`web/src/lib/checks/engine.ts`) so the checks UI needs no new
/// type to render one.
///
/// An unbalanced transaction and a failed balance assertion are DIAGNOSTICS, not
/// parse errors: the journal always opens, and neither ever blocks opening,
/// editing or reloading. See [`crate::parse::check_transaction_balances`] and
/// [`crate::assertions::check_balance_assertions`] for why.
///
/// The same shape also carries the three STOCK findings — see
/// [`journal_to_stock_diagnostics`], which is why `rule` and `severity` are no
/// longer a two-value and a one-value enum.
///
/// # The two anchors
///
/// A finding points at ONE of two things, never both and never neither:
/// `txn_index` for anything wrong inside a transaction, `account` for anything
/// wrong in an `account` DIRECTIVE (see [`journal_to_tag_diagnostics`], the only
/// producer of the second kind). Both are skipped when absent, so a transaction
/// finding still serializes to exactly the four keys it always did and the
/// golden fixtures are unmoved.
///
/// A directive is anchored by NAME rather than by file and line. The SPA already
/// holds every declaration's full position — file (`adisourcepos.sourceName`,
/// the `include`d file where that is where it was declared) and line — from
/// `/accounts`, so the name is all it needs to find it.
#[derive(Debug, Serialize)]
pub struct WireDiagnostic {
    /// 0-based index into the SAME transactions array `/transactions` serves,
    /// so the UI can flag the row. Absent for a finding about an `account`
    /// directive, which has no transaction to point at.
    #[serde(rename = "txnIndex", skip_serializing_if = "Option::is_none")]
    pub(crate) txn_index: Option<usize>,
    /// The declaring account, for a finding about an `account` directive.
    /// Absent for every transaction-anchored rule.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) account: Option<String>,
    /// One of [`DIAGNOSTIC_RULES`].
    pub(crate) rule: &'static str,
    /// `"error"` or `"warning"`; the SPA's `Severity` is `info|warning|error`.
    pub(crate) severity: &'static str,
    /// Human-readable, hledger-style.
    pub(crate) message: String,
}

/// Diagnostic severity for the two hledger-level rules: both are errors.
const DIAGNOSTIC_ERROR: &str = "error";

/// Diagnostic severity for the three stock rules and for `account-tag`. They
/// describe a journal hledger itself accepts — an unknown cost basis is a gap in
/// the data, not a broken entry; an unreadable account tag is a directive we
/// ignored, and the report still renders correct-by-fallback numbers — so they
/// are warnings, and never promoted to errors.
const DIAGNOSTIC_WARNING: &str = "warning";

/// Diagnostic severity for a finding that describes a legitimate bookkeeping
/// choice with a consequence worth knowing (`recurring-billing-clearing`):
/// nothing is wrong, but a figure is hidden because of it.
const DIAGNOSTIC_INFO: &str = "info";

/// Every ENGINE `rule` value, in the order the drawer groups them. The first
/// two are hledger-level errors; `assert-rule` is an hledger 2 `assert`
/// directive that failed (an error) or that Ledgeline can't check (a warning,
/// [`journal_to_assert_diagnostics`]); `strict-syntax` and `csv-include` are what
/// the parser read but hledger 2 would refuse or read differently,
/// `include-skipped` what a wildcard include matches and only hledger reads, and `lots`
/// an entry or `lots:` tag hledger 2's lot tracking refuses
/// ([`journal_to_parse_diagnostics`]); `auto-rule` is an `=` rule hledger `--auto`
/// would refuse the journal over and `auto-account` one posting to an account
/// nothing else names ([`journal_to_auto_diagnostics`]); `account-tag` is the
/// journal's own `account` directives and `commodity-tag` a `commodity`
/// directive's Ledgeline-only tag (a `currency:` that isn't a code,
/// [`journal_to_parse_diagnostics`]); `untyped-parent` an untyped account
/// with postings whose subaccounts are typed, and `untyped-type-name` one named
/// for its type in another language; `kpi-type-mismatch` is a `kpi:` role on
/// an account of the wrong type; `recurring-billing-clearing` and
/// `customer-name-variants` are the startup-metrics findings
/// ([`journal_to_saas_diagnostics`]); the last three are the stock findings from
/// the holdings engine.
///
/// `/api/diagnostics` follows these with the five local check rules
/// (`crate::view::checks`). The SPA no longer allow-lists rule ids:
/// the engine is the only producer of every rule.
pub const DIAGNOSTIC_RULES: [&str; 20] = [
    "unbalanced",
    "assertion",
    "assert-rule",
    "strict-syntax",
    "csv-include",
    "include-skipped",
    "lots",
    "auto-rule",
    "auto-account",
    "account-tag",
    "commodity-tag",
    "duplicate-account-declaration",
    "untyped-parent",
    "untyped-type-name",
    "kpi-type-mismatch",
    "recurring-billing-clearing",
    "customer-name-variants",
    "stock-missing-basis",
    "stock-negative",
    "stock-unpriced",
];

/// Every diagnostic in `journal`: the unbalanced transactions first (in file
/// order), then the failed balance assertions (in hledger's evaluation order,
/// which is date order and deliberately preserved).
///
/// A check whose arithmetic overflows `i128` — unreachable for a real journal,
/// since a literal that large is already rejected at parse — contributes
/// nothing rather than aborting the payload. The journal must always open, and
/// the frozen wire contract has no third `rule` to report the failure under.
#[must_use]
pub fn journal_to_diagnostics(journal: &Journal) -> Vec<WireDiagnostic> {
    let failures = crate::assertions::check_balance_assertions(journal).unwrap_or_default();
    diagnostics_with_assertions(journal, &failures)
}

/// [`journal_to_diagnostics`] with the assertion check already run, for a
/// caller that keeps the raw failures too (the journal view's running-balance
/// marks) rather than checking the journal twice.
#[must_use]
pub fn diagnostics_with_assertions(
    journal: &Journal,
    failures: &[crate::assertions::AssertionFailure],
) -> Vec<WireDiagnostic> {
    let unbalanced = crate::parse::check_transaction_balances(journal)
        .unwrap_or_default()
        .into_iter()
        .map(|failure| WireDiagnostic {
            txn_index: Some(failure.transaction_index),
            account: None,
            rule: "unbalanced",
            severity: DIAGNOSTIC_ERROR,
            message: failure.message(),
        });
    let assertions = failures.iter().map(|failure| WireDiagnostic {
        txn_index: Some(failure.transaction_index),
        account: None,
        rule: "assertion",
        severity: DIAGNOSTIC_ERROR,
        message: failure.message(),
    });
    unbalanced.chain(assertions).collect()
}

/// The hledger 2 `assert` rules that failed (`assert-rule` errors) or that
/// Ledgeline can't evaluate (`assert-rule` warnings), each located at its
/// `assert` line, as [`crate::assert_rules::check_assert_rules`] checks them.
/// `today` (ISO) resolves a rule's relative dates.
#[must_use]
pub fn journal_to_assert_diagnostics(journal: &Journal, today: &str) -> Vec<WireDiagnostic> {
    let source_names = SourceNames::new(journal);
    crate::assert_rules::check_assert_rules(journal, today)
        .into_iter()
        .map(|check| {
            let rule = &journal.assert_rules[check.rule];
            WireDiagnostic {
                txn_index: None,
                account: None,
                rule: "assert-rule",
                severity: match check.outcome {
                    crate::assert_rules::AssertOutcome::Failed => DIAGNOSTIC_ERROR,
                    crate::assert_rules::AssertOutcome::Unchecked => DIAGNOSTIC_WARNING,
                },
                message: format!(
                    "{}:{}: {}",
                    source_names.of(&rule.source_file),
                    rule.position.line,
                    check.message
                ),
            }
        })
        .collect()
}

/// The parser's own findings ([`Journal::findings`]) as diagnostics: syntax
/// hledger 1 read and hledger 2 refuses (`strict-syntax`, an error, since
/// hledger 2 will not open the book), CSV data included into the journal
/// that can't be converted (`csv-include`: an error when hledger 2 refuses the
/// book over it too, a warning when only Ledgeline doesn't read it; its
/// transactions are missing either way), and a
/// `commodity` directive's Ledgeline-only tag with a value Ledgeline can't use
/// (`commodity-tag`, a warning: the tag is ignored). None ever refuses the
/// journal.
#[must_use]
pub fn journal_to_parse_diagnostics(journal: &Journal) -> Vec<WireDiagnostic> {
    let source_names = SourceNames::new(journal);
    journal
        .findings
        .iter()
        .filter_map(|finding| {
            let (rule, severity) = match finding.kind {
                FindingKind::Strict => ("strict-syntax", DIAGNOSTIC_ERROR),
                FindingKind::CsvInclude => ("csv-include", DIAGNOSTIC_ERROR),
                FindingKind::CsvUnread => ("csv-include", DIAGNOSTIC_WARNING),
                FindingKind::IncludeSkipped => ("include-skipped", DIAGNOSTIC_WARNING),
                FindingKind::Lots => ("lots", DIAGNOSTIC_ERROR),
                // Reported with the rule's other problems
                // ([`journal_to_auto_diagnostics`]).
                FindingKind::AutoRule => return None,
                FindingKind::CommodityTag => ("commodity-tag", DIAGNOSTIC_WARNING),
            };
            Some(WireDiagnostic {
                txn_index: finding.transaction,
                account: finding.account.clone(),
                rule,
                severity,
                message: format!(
                    "{}:{}: {}",
                    source_names.of(&finding.source_file),
                    finding.line,
                    finding.message
                ),
            })
        })
        .collect()
}

/// The `=` rule findings ([`crate::auto::rule_findings`]) as diagnostics:
/// `auto-rule` errors on the transaction a rule
/// would make hledger `--auto` refuse — which can only happen on a journal the
/// rules were applied to — and `auto-account` warnings on an account only a
/// rule names. Neither ever refuses the journal.
#[must_use]
pub fn journal_to_auto_diagnostics(journal: &Journal) -> Vec<WireDiagnostic> {
    use crate::auto::RuleProblem;
    crate::auto::rule_findings(journal)
        .into_iter()
        .map(|finding| {
            let message = finding.message(journal);
            match finding.problem {
                RuleProblem::Refused { position, .. }
                | RuleProblem::Unbalanced { position, .. }
                | RuleProblem::Assignment { position } => WireDiagnostic {
                    txn_index: Some(position),
                    account: None,
                    rule: "auto-rule",
                    severity: DIAGNOSTIC_ERROR,
                    message,
                },
                RuleProblem::UnknownAccount { account } => WireDiagnostic {
                    txn_index: None,
                    account: Some(account),
                    rule: "auto-account",
                    severity: DIAGNOSTIC_WARNING,
                    message,
                },
            }
        })
        .collect()
}

/// One `account`-directive tag whose values are a CLOSED vocabulary, paired
/// with the reader's own parser and the codes to name when it says no.
///
/// Keeping the parser here rather than a second copy of each word list is the
/// point: this reports exactly what the reader will ignore, so the two can never
/// disagree about which spellings are real. `bsterm:`, for one, accepts seven
/// spellings while naming two — deliberately (see
/// [`parse_bs_term_tag`](crate::reports::parse_bs_term_tag)) — and a diagnostic
/// built from the word list instead of the parser would warn about every journal
/// that used a documented synonym.
struct ClosedTag {
    /// The tag key as written in the directive.
    tag: &'static str,
    /// The reader's parser: `false` for a value it will not recognize.
    recognizes: fn(&str) -> bool,
    /// The alternatives, named in the message because a "that's wrong" with no
    /// "try these" leads nowhere.
    codes: &'static str,
    /// What ignoring this tag actually COSTS, in words, completing the sentence
    /// "the tag is ignored and …".
    ///
    /// Naming the fallback per tag rather than saying "the tag is ignored" and
    /// stopping is the difference between a warning a user can act on and one
    /// they cannot. The reader who sees only "is not one of cost, unrealized"
    /// has no way to tell whether the numbers on screen are wrong, and the
    /// answer differs per tag — so a generic clause would be reassuring for
    /// `bsterm:` and dangerously misleading for `valuation:`.
    consequence: &'static str,
}

/// Every account tag with a closed vocabulary, in the order a single account's
/// findings are reported: broadest classification first. `type:` picks the
/// statement, `issection:` the P&L box, `cfsection:` the cash-flow section,
/// `bsterm:` the balance-sheet half,
/// `holdings:` the tab, `valuation:` the role within it, and `kpi:` the
/// account's role in the startup metrics (it changes no statement, so it comes
/// last).
///
/// All eight degrade to "undeclared" when unreadable, which is what lets this be
/// a warning list rather than a refusal — and each one's `consequence` says
/// which fallback it landed on.
const CLOSED_TAGS: [ClosedTag; 8] = [
    ClosedTag {
        tag: ACCOUNT_TYPE_TAG,
        recognizes: |value| parse_account_type_tag(value).is_some(),
        codes: "A, L, E, R, X, C, V, G, Asset, Liability, Equity, Revenue, Expense, Cash, \
                Conversion, Gain",
        consequence: "the type is inferred from the account name instead",
    },
    ClosedTag {
        tag: IS_SECTION_TAG,
        recognizes: |value| parse_is_section_tag(value).is_some(),
        codes: "revenue, cogs, opex, depreciation, interest, tax, other",
        consequence: "the account falls to the default section inference",
    },
    ClosedTag {
        tag: CF_SECTION_TAG,
        recognizes: |value| parse_cf_section_tag(value).is_some(),
        codes: "operating, investing, financing, cash",
        consequence: "the account falls to the default cash-flow section for its type",
    },
    ClosedTag {
        tag: BS_TERM_TAG,
        recognizes: |value| parse_bs_term_tag(value).is_some(),
        codes: "current, noncurrent",
        consequence: "the account falls to the adaptive default grouping",
    },
    ClosedTag {
        tag: HOLDINGS_TAG,
        recognizes: |value| parse_holdings_tag(value).is_some(),
        codes: "stocks, other, none",
        consequence: "the account is classified mechanically (does it hold a non-currency \
                      commodity?)",
    },
    ClosedTag {
        tag: VALUATION_TAG,
        recognizes: |value| parse_valuation_tag(value).is_some(),
        codes: "cost, unrealized, depreciation, adjustment",
        // The one consequence that must name a NUMBER the user will see.
        //
        // The other four cost a misfiling: something lands in the wrong box and
        // the totals still add up. This one silently replaces a real gain with
        // zero, because an account that was meant to carry a mark-to-market
        // adjustment gets folded back into its own basis — and a zero gain is
        // indistinguishable from a holding that genuinely has not moved. This
        // project has been bitten by "the report reads zero" before, and a user
        // who sees a zero gain cannot connect it to "is not one of cost,
        // unrealized" unless the sentence joins the two for them.
        consequence: "the account is treated as cost basis, so any unrealized gain on this \
                      holding will read as zero",
    },
    ClosedTag {
        tag: KPI_TAG,
        recognizes: |value| parse_kpi_tag(value).is_some(),
        // `KpiRole::ALL`'s codes, in order — pinned by `tag_diagnostics.rs`.
        codes: "recurring, usage, deferred-revenue, sales-marketing, rnd, ga, receivable, \
                payable, prepaid",
        consequence: "the account has no startup-metric role of its own, so Insights' startup \
                      metrics leave it out (or use its parent's role)",
    },
    // `closed:` hides an account from the pickers after its date
    // and warns about a later posting (`crate::accounts::closed`).
    ClosedTag {
        tag: crate::accounts::closed::CLOSED_TAG,
        recognizes: crate::accrual::is_iso_date,
        codes: "the dates written YYYY-MM-DD",
        consequence: "the account is not treated as closed",
    },
];

/// The journal's unreadable `account`-directive tags, one warning each.
///
/// These tags used to be REFUSALS — a `ReportError` that became a `400` and
/// took the whole tab down, so a single mistyped `issection:` emptied the P&L and
/// a mistyped `holdings:` emptied both Holdings tabs, Insights, and (through
/// [`journal_to_stock_diagnostics`]'s `let Ok(..) else`) the drawer's own
/// `stock-*` findings. Being loud about a typo was right; spending the whole
/// report to do it was not. The value is ignored, the fallback renders, and the
/// finding says so by name.
///
/// Each message carries BOTH halves of that: the old refusal's sentence (the
/// account, the tag, the value as written, the codes that would have worked)
/// and then what ignoring the tag cost — see [`ClosedTag::consequence`]. The
/// second half is not decoration. A warning that a value "is not one of cost,
/// unrealized" leaves the reader unable to tell whether the numbers on screen
/// are wrong, and for `valuation:` they are: the gain reads zero.
///
/// COLLECT-AND-CONTINUE, not short-circuit — `assertions::check_balance_assertions`'
/// argument, which applies verbatim: a tool that reports the first break and
/// hides the rest is a worse tool. Ten misspelt directives produce ten findings,
/// in DECLARATION order and then in [`CLOSED_TAGS`] order, so the sequence is a
/// function of the journal alone and the golden fixtures are stable.
///
/// An EMPTY value (`; issection:`) is not a finding. It already means "no
/// declaration" to every one of the readers, and a warning about a value
/// the user never wrote would be noise.
///
/// After those come the readable tags that are ignored anyway because they
/// belong to the OTHER statement (see [`statement_tag_diagnostics`]), and then
/// the declared types that contradict everything else about their account (see
/// [`type_contradiction`]).
#[must_use]
pub fn journal_to_tag_diagnostics(journal: &Journal) -> Vec<WireDiagnostic> {
    let declared = declared_types(&account_decls(journal));
    let contradictions: Vec<TypeContradiction<'_>> = journal
        .accounts
        .iter()
        .filter_map(|decl| type_contradiction(decl, &declared))
        .collect();
    let contradicted: HashSet<&str> = contradictions.iter().map(|c| c.account()).collect();

    let mut findings = unreadable_tag_diagnostics(journal);
    findings.extend(statement_tag_diagnostics(
        journal,
        &AccountTypes::from_declared(declared.clone()),
        &contradicted,
    ));
    findings.extend(contradictions.iter().map(TypeContradiction::diagnostic));
    findings.extend(kpi_type_mismatches(
        journal,
        &AccountTypes::from_declared(declared.clone()),
    ));
    findings.extend(duplicate_declaration_diagnostics(journal));
    findings.extend(untyped_parent_diagnostics(journal, &declared));
    findings.extend(untyped_type_name_diagnostics(journal, &declared));
    findings
}

/// The rule id of [`untyped_parent_diagnostics`].
pub const UNTYPED_PARENT: &str = "untyped-parent";

/// `untyped-parent`: an account with postings of its own and no type (none
/// declared on it or above it, and a name that implies none) whose declared
/// subaccounts all agree on one. One warning per account, in name order.
///
/// A posting is classified by its own account's type, so reports leave these
/// postings out, as hledger does, while the parent's report rows read its
/// subaccounts' type. Declaring the parent's type puts them back.
fn untyped_parent_diagnostics(
    journal: &Journal,
    declared: &BTreeMap<String, AccountType>,
) -> Vec<WireDiagnostic> {
    let posted: BTreeSet<&str> = journal
        .transactions
        .iter()
        .flat_map(|txn| &txn.postings)
        .map(|posting| posting.account.0.as_str())
        .collect();
    crate::reports::account_types::untyped_parents_with_postings(posted, declared)
        .into_iter()
        .map(|(name, ty)| {
            let root = root_type(ty);
            WireDiagnostic {
                txn_index: None,
                account: Some(name.to_string()),
                rule: UNTYPED_PARENT,
                severity: DIAGNOSTIC_WARNING,
                message: format!(
                    "account '{name}' has postings of its own but no type, so reports leave \
                     them out; its declared subaccounts are {} accounts, so declare its type \
                     (`account {name}  ; type: {}`) or move the postings to a subaccount",
                    type_word(root),
                    type_code(root),
                ),
            }
        })
        .collect()
}

/// The rule id of [`untyped_type_name_diagnostics`].
pub const UNTYPED_TYPE_NAME: &str = "untyped-type-name";

/// `untyped-type-name`: an account with no type whose name is a type's word
/// in another language ([`crate::reports::name_hint`]: `ingresos` is Spanish
/// for revenue). One warning per account the word names, in name order,
/// counting the postings below it that reports leave out.
///
/// Only postings no type reaches count, so an English root (`assets:girokonto`
/// is an asset already) and a declared ancestor never warn; nor do unbalanced
/// `(account)` postings, Reporter's trackers (`track:`), or an account
/// `untyped-parent` already names.
fn untyped_type_name_diagnostics(
    journal: &Journal,
    declared: &BTreeMap<String, AccountType>,
) -> Vec<WireDiagnostic> {
    let tracked: HashSet<&str> = journal
        .accounts
        .iter()
        .filter(|decl| {
            decl.tags
                .iter()
                .any(|(key, _)| key.eq_ignore_ascii_case("track"))
        })
        .map(|decl| decl.name.0.as_str())
        .collect();
    let posted: BTreeSet<&str> = journal
        .transactions
        .iter()
        .flat_map(|txn| &txn.postings)
        .filter(|posting| posting.ptype != PostingType::Virtual)
        .map(|posting| posting.account.0.as_str())
        .collect();
    let named_by_parent_rule = crate::reports::account_types::untyped_parents_with_postings(
        posted.iter().copied(),
        declared,
    );
    let mut named: BTreeMap<String, (crate::reports::NameHint, usize)> = BTreeMap::new();
    for account in posted {
        if resolve_account_type(account, declared).is_some()
            || crate::lots::config::self_and_ancestors(account).any(|a| tracked.contains(a))
        {
            continue;
        }
        let Some(hint) = crate::reports::name_hint(account) else {
            continue;
        };
        if named_by_parent_rule.contains_key(hint.account.as_str()) {
            continue;
        }
        named
            .entry(hint.account.clone())
            .or_insert_with(|| (hint, 0))
            .1 += 1;
    }
    named
        .into_iter()
        .map(|(name, (hint, accounts))| {
            let whose = match accounts {
                1 => "an account's postings".to_string(),
                n => format!("{n} accounts' postings"),
            };
            WireDiagnostic {
                txn_index: None,
                account: Some(name.clone()),
                rule: UNTYPED_TYPE_NAME,
                severity: DIAGNOSTIC_WARNING,
                message: format!(
                    "account '{name}' has no type, so reports leave out {whose}; '{}' is the \
                     {} word for {}, so declare its type (`account {name}  ; type: {}`)",
                    hint.word,
                    crate::reports::languages_text(&hint.languages),
                    type_word_for_name(hint.account_type),
                    crate::accounts::overview::single_letter(hint.account_type),
                ),
            }
        })
        .collect()
}

/// What a type's word means, for [`untyped_type_name_diagnostics`].
fn type_word_for_name(ty: AccountType) -> &'static str {
    match ty {
        AccountType::Asset => "assets",
        AccountType::Liability => "liabilities",
        AccountType::Equity | AccountType::Conversion => "equity",
        AccountType::Revenue | AccountType::Gain => "revenue",
        AccountType::Expense => "expenses",
        AccountType::Cash => "a bank or cash account",
    }
}

/// The rule id of [`duplicate_declaration_diagnostics`].
pub const DUPLICATE_ACCOUNT_DECLARATION: &str = "duplicate-account-declaration";

/// `duplicate-account-declaration`: an account with more than one `account`
/// directive, one warning per account in declaration order, naming every
/// `file:line` it is declared at.
///
/// hledger accepts a repeat without a word (`check --strict` passes), and
/// Ledgeline reads it the way hledger does ([`AccountDeclaration::repeats`]),
/// so nothing is wrong with the numbers. It is still worth a warning: the
/// declarations can disagree (a type, a tag), only one of them is the one an
/// editor changes, and the usual cause is a copied header (each year's file
/// declaring the same accounts) that nobody meant to keep twice.
///
/// Account-anchored, so the account's `problems:` tag hides it, and the
/// `ignore-problems-through` cutoff never does: a declaration has no date.
fn duplicate_declaration_diagnostics(journal: &Journal) -> Vec<WireDiagnostic> {
    journal
        .accounts
        .iter()
        .filter(|decl| !decl.repeats.is_empty())
        .map(|decl| {
            let name = &decl.name.0;
            // `file:line` per distinct line, with how many times it was read:
            // a file included twice declares everything in it twice, at the
            // same line.
            let mut sites: Vec<(String, usize)> = Vec::new();
            for directive in decl.directives() {
                let site = format!(
                    "{}:{}",
                    journal_relative_name(journal, &directive.source_file),
                    directive.position.line
                );
                match sites.iter_mut().find(|(seen, _)| *seen == site) {
                    Some((_, count)) => *count += 1,
                    None => sites.push((site, 1)),
                }
            }
            let places: Vec<String> = sites
                .iter()
                .map(|(site, count)| match count {
                    1 => site.clone(),
                    n => format!("{site} (read {n} times: its file is included more than once)"),
                })
                .collect();
            let places = match places.as_slice() {
                [only] => only.clone(),
                [first, second] => format!("{first} and {second}"),
                [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
                [] => String::new(),
            };
            // The types the directives write, when they disagree (all of them
            // are among the merged tags).
            let mut written = decl
                .tags
                .iter()
                .filter(|(key, _)| key == ACCOUNT_TYPE_TAG)
                .map(|(_, value)| value.trim().to_lowercase());
            let first_written = written.next();
            let disagree = written.any(|value| Some(value) != first_written);
            let taken = decl
                .tags
                .iter()
                .find(|(key, _)| key == ACCOUNT_TYPE_TAG)
                .map(|(_, value)| value.trim());
            let types = match (disagree, taken) {
                (true, Some(taken)) => format!(
                    " Their `type:` tags disagree; hledger uses `type: {taken}`, so Ledgeline \
                     does too."
                ),
                _ => String::new(),
            };
            WireDiagnostic {
                txn_index: None,
                account: Some(name.clone()),
                rule: DUPLICATE_ACCOUNT_DECLARATION,
                severity: DIAGNOSTIC_WARNING,
                message: format!(
                    "account '{name}' is declared {} times: at {places}. hledger reads them as \
                     one account, with the tags of every declaration.{types} Keep one \
                     declaration and delete the others; until then, the Accounts editor changes \
                     the first.",
                    decl.repeats.len() + 1,
                ),
            }
        })
        .collect()
}

/// `file`, for a message: its path relative to the main journal's folder
/// when it is inside it (`2025/accounts.journal`), else its bare file name.
/// Never an absolute path (see [`WireJournalInfo`]'s `file`).
pub(crate) fn journal_relative_name(journal: &Journal, file: &Path) -> String {
    let main = journal.source_files.first();
    let file = if file.as_os_str().is_empty() {
        main.map_or(Path::new(&journal.source_name), PathBuf::as_path)
    } else {
        file
    };
    let relative = main
        .and_then(|main| main.parent())
        .and_then(|dir| file.strip_prefix(dir).ok())
        .filter(|rest| !rest.as_os_str().is_empty());
    match relative {
        Some(rest) => rest.to_string_lossy().replace('\\', "/"),
        None => file.file_name().map_or_else(
            || file.to_string_lossy().into_owned(),
            |name| name.to_string_lossy().into_owned(),
        ),
    }
}

/// `kpi-type-mismatch`: an account that DECLARES a readable `kpi:` role whose
/// effective root type is not the one the role expects ([`expected_type`]),
/// one warning per account in declaration order.
///
/// Only the declaring account is reported: a subaccount inheriting the role is
/// the same mistake, and the ancestor's finding already names it. An account
/// whose role comes from the receivable/payable NAME inference declares
/// nothing, so it can never fire. An account with no resolvable type has
/// nothing to contradict and is skipped too.
fn kpi_type_mismatches(journal: &Journal, types: &AccountTypes) -> Vec<WireDiagnostic> {
    journal
        .accounts
        .iter()
        .filter_map(|decl| {
            let role = decl
                .tags
                .iter()
                .find(|(key, _)| key == KPI_TAG)
                .and_then(|(_, value)| parse_kpi_tag(value))?;
            // A tag on a parent stands for the accounts beneath it.
            let actual = root_type(types.resolve_group(&decl.name.0)?);
            let expected = expected_type(role);
            (actual != expected).then(|| WireDiagnostic {
                txn_index: None,
                account: Some(decl.name.0.clone()),
                rule: "kpi-type-mismatch",
                severity: DIAGNOSTIC_WARNING,
                message: format!(
                    "account '{}' declares `kpi: {}`, which belongs on {} account, but the \
                     account is {} account; Insights' startup metrics still read it as {}, so \
                     check the tag or the account's `type:`",
                    decl.name.0,
                    role.code(),
                    with_article(expected),
                    with_article(actual),
                    role.code()
                ),
            })
        })
        .collect()
}

/// "an asset", "a revenue", … — the type's wire code with its article.
fn with_article(ty: AccountType) -> String {
    let code = ty.code();
    let article = if code.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    };
    format!("{article} {code}")
}

/// The startup-metrics findings that read transactions:
/// `recurring-billing-clearing` first, then `customer-name-variants`. Both are
/// single passes; a journal without a `kpi: recurring` role or `customer:`
/// tags gets nothing. (`kpi-type-mismatch` is about `account` directives, so it
/// is reported with them, by [`journal_to_tag_diagnostics`].)
#[must_use]
pub fn journal_to_saas_diagnostics(journal: &Journal) -> Vec<WireDiagnostic> {
    journal_to_saas_diagnostics_with(journal, &Suppression::none())
}

/// [`journal_to_saas_diagnostics`], leaving out what `suppression` hides
/// BEFORE grouping: a transaction whose tags or date hide the rule is not
/// counted (nor named, nor anchored to), and a recurring account whose
/// `problems:` tag (own or inherited) hides `recurring-billing-clearing` has
/// no finding at all.
#[must_use]
pub fn journal_to_saas_diagnostics_with(
    journal: &Journal,
    suppression: &Suppression,
) -> Vec<WireDiagnostic> {
    let mut findings = billing_clearing_diagnostics(journal, suppression);
    findings.extend(customer_variant_diagnostics(journal, suppression));
    findings
}

/// True when some posting in `txn` to an account resolving to `role` DEBITS
/// (positive quantity) or CREDITS (negative) in some commodity.
fn moves(
    posting: &Posting,
    resolve: &dyn Fn(&str) -> Option<KpiRole>,
    role: KpiRole,
    debit: bool,
) -> bool {
    resolve(&posting.account.0) == Some(role)
        && posting.amounts.iter().any(|amount| {
            if debit {
                amount.quantity.mantissa > 0
            } else {
                amount.quantity.mantissa < 0
            }
        })
}

/// `recurring-billing-clearing`: a transaction that DEBITS a `kpi: recurring`
/// account and CREDITS a `kpi: deferred-revenue` one — the "move to deferred"
/// half of the invoice → revenue → deferred pattern. One `info` per recurring
/// account, anchored to the first such transaction, with the count.
///
/// Transaction-anchored (the drawer keeps exactly one anchor and the
/// transaction is the useful one), so the account is named in the message.
fn billing_clearing_diagnostics(
    journal: &Journal,
    suppression: &Suppression,
) -> Vec<WireDiagnostic> {
    const RULE: &str = "recurring-billing-clearing";
    let declared = declared_kpi_roles(&journal.accounts);
    if !declared.values().any(|role| *role == KpiRole::Recurring) {
        return Vec::new();
    }
    let types = AccountTypes::new(&account_decls(journal));
    let resolver = kpi_resolver(&declared, &types);
    let resolve = |account: &str| resolver(account);
    // account → (first position, count).
    let mut seen: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for (position, txn) in journal.transactions.iter().enumerate() {
        if suppression.hides_txn(journal, position, RULE).is_some()
            || !txn
                .postings
                .iter()
                .any(|posting| moves(posting, &resolve, KpiRole::DeferredRevenue, false))
        {
            continue;
        }
        let debited: BTreeSet<&str> = txn
            .postings
            .iter()
            .filter(|posting| moves(posting, &resolve, KpiRole::Recurring, true))
            .map(|posting| posting.account.0.as_str())
            .filter(|account| !suppression.account_hides(account, RULE))
            .collect();
        for account in debited {
            seen.entry(account).or_insert((position, 0)).1 += 1;
        }
    }
    let mut rows: Vec<(&str, (usize, usize))> = seen.into_iter().collect();
    rows.sort_by_key(|&(account, (first, _))| (first, account));
    rows.into_iter()
        .map(|(account, (first, count))| {
            let txn = &journal.transactions[first];
            WireDiagnostic {
                txn_index: Some(first),
                account: None,
                rule: RULE,
                severity: DIAGNOSTIC_INFO,
                message: format!(
                    "recurring-revenue account '{account}' is debited against deferred revenue \
                     in {count} transaction{} (first: {} {}): revenue is booked at invoice and \
                     moved to deferred, so per-customer startup metrics there would be \
                     billings, not MRR; put `customer:` on the recognition lines instead",
                    if count == 1 { "" } else { "s" },
                    txn.date,
                    txn.description
                ),
            }
        })
        .collect()
}

/// The legal-form suffixes [`customer_key`] drops.
const LEGAL_SUFFIXES: [&str; 9] = ["inc", "llc", "ltd", "corp", "co", "gmbh", "plc", "sa", "bv"];

/// The key two `customer:` spellings of the same customer share: lowercased,
/// split into WORDS on anything that is not a letter or digit, ONE trailing word
/// dropped when it is a legal suffix ([`LEGAL_SUFFIXES`]) and at least one word
/// would remain, then the words joined with nothing between them.
///
/// Word-wise, not character-wise, on purpose: `Acme Co`, `Acme, Co.` and
/// `ACME CO` all become `acme`, while `Costco` stays `costco` (its `co` is not a
/// word) and a customer actually called `Co` keeps its name. Joining without a
/// separator is what makes `Acme-Labs` and `Acme Labs` agree, and it is also why
/// `Acme` and `Acme Labs` (`acme` vs `acmelabs`) never do.
fn customer_key(name: &str) -> String {
    let lowered = name.to_lowercase();
    let mut words: Vec<&str> = lowered
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    if words.len() > 1
        && words
            .last()
            .is_some_and(|last| LEGAL_SUFFIXES.contains(last))
    {
        words.pop();
    }
    words.concat()
}

/// `customer-name-variants`: two or more distinct `customer:` values (posting
/// or transaction tags, trimmed) with the same [`customer_key`]. A posting (or
/// transaction) that carries `customer-id:` is keyed by its id and is left out
/// entirely, in both directions. The startup
/// metrics match customers exactly and never merge these silently, so this
/// says so — once per group, in first-appearance order, anchored to the first
/// transaction of the earliest variant and naming every variant with its first
/// transaction's date and description.
fn customer_variant_diagnostics(
    journal: &Journal,
    suppression: &Suppression,
) -> Vec<WireDiagnostic> {
    const RULE: &str = "customer-name-variants";
    // Each distinct value with its first position, in first-seen order.
    let mut first_seen: Vec<(&str, usize)> = Vec::new();
    let mut known: HashSet<&str> = HashSet::new();
    for (position, txn) in journal.transactions.iter().enumerate() {
        if suppression.hides_txn(journal, position, RULE).is_some() {
            continue;
        }
        // A tag set carrying `customer-id:` is keyed by the id, so its
        // `customer:` is only a display name and two spellings of it are the
        // same customer to the startup metrics: never a finding.
        let named = |tags: &'_ [(String, String)]| {
            !tags
                .iter()
                .any(|(key, value)| key == "customer-id" && !value.trim().is_empty())
        };
        let values = std::iter::once(&txn.tags)
            .chain(txn.postings.iter().map(|posting| &posting.tags))
            .filter(|tags| named(tags))
            .flat_map(|tags| tags.iter())
            .filter(|(key, _)| key == "customer")
            .map(|(_, value)| value.trim())
            .filter(|value| !value.is_empty());
        for value in values {
            if known.insert(value) {
                first_seen.push((value, position));
            }
        }
    }
    let mut groups: Vec<(String, Vec<(&str, usize)>)> = Vec::new();
    for (value, position) in first_seen {
        let key = customer_key(value);
        match groups.iter_mut().find(|(group, _)| *group == key) {
            Some((_, members)) => members.push((value, position)),
            None => groups.push((key, vec![(value, position)])),
        }
    }
    groups
        .into_iter()
        .filter(|(_, members)| members.len() > 1)
        .map(|(_, members)| {
            let listed: Vec<String> = members
                .iter()
                .map(|&(value, position)| {
                    let txn = &journal.transactions[position];
                    format!("'{value}' ({} {})", txn.date, txn.description)
                })
                .collect();
            WireDiagnostic {
                txn_index: Some(members[0].1),
                account: None,
                rule: RULE,
                severity: DIAGNOSTIC_WARNING,
                message: format!(
                    "customer names {} differ only by case, punctuation or a legal suffix; \
                     startup metrics count them as {} different customers, so use one spelling",
                    listed.join(", "),
                    members.len()
                ),
            }
        })
        .collect()
}

/// The two statements an account can be reported on. Cash flow is not a third:
/// its lines are the changes in balance-sheet accounts, and revenue and expense
/// reach it only as net income.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Statement {
    BalanceSheet,
    IncomeStatement,
}

impl Statement {
    /// The statement an account of type `ty` is reported on.
    fn of(ty: AccountType) -> Self {
        match root_type(ty) {
            AccountType::Revenue | AccountType::Expense => Self::IncomeStatement,
            _ => Self::BalanceSheet,
        }
    }

    /// "balance-sheet" / "income-statement", as an adjective.
    fn adjective(self) -> &'static str {
        match self {
            Self::BalanceSheet => "balance-sheet",
            Self::IncomeStatement => "income-statement",
        }
    }
}

/// An `account` tag that only one statement reads, paired with what the
/// warning says when it sits on an account of the other one.
struct StatementTag {
    /// The tag key as written in the directive.
    tag: &'static str,
    /// The only statement whose accounts this tag does anything for.
    statement: Statement,
    /// Whether a value counts as a declaration worth reporting. A closed tag
    /// whose value is unreadable already has its own finding in
    /// [`unreadable_tag_diagnostics`], so it is not reported twice.
    declares: fn(&str) -> bool,
    /// Completes "account 'x' declares `tag:` but …".
    ignored_because: &'static str,
}

/// "On the income statement only": the clause both P&L tags share.
const OFF_THE_INCOME_STATEMENT: &str = "is a balance-sheet account; the tag is ignored and the \
     account stays off the income statement, which shows only revenue and expense accounts";

/// "On the balance sheet only": the clause both balance-sheet tags share.
const OFF_THE_BALANCE_SHEET: &str = "is a revenue or expense account; the tag is ignored, \
     because the balance sheet shows only asset, liability and equity accounts";

/// "On the cash-flow statement only": the clause both cash-flow tags share.
const ONLY_THROUGH_NET_INCOME: &str = "is a revenue or expense account; the tag is ignored, \
     because the statement of cash flows counts these accounts only through net income";

/// A non-empty value: the rule for the free-text tags.
fn non_empty(value: &str) -> bool {
    !value.trim().is_empty()
}

/// Every tag that one statement alone reads, and the statement it
/// belongs to. `type:` picks the statement; these all refine a position WITHIN one, so
/// on an account of the other statement each of them does nothing:
///
/// | tag          | read by                             |
/// |--------------|-------------------------------------|
/// | `issection:` | income statement: the box           |
/// | `isgroup:`   | income statement: the line          |
/// | `bsgroup:`   | balance sheet: the line             |
/// | `bsterm:`    | balance sheet (and cash flow): the half |
/// | `cfsection:` | cash flow: the section of a balance-sheet account's change |
/// | `cfgroup:`   | cash flow: the line of that change  |
///
/// The cash-flow tags count as balance-sheet tags: an equity account's
/// `cfsection:` is meaningful (it is a financing flow), a revenue account's is
/// not.
const STATEMENT_TAGS: [StatementTag; 6] = [
    StatementTag {
        tag: IS_SECTION_TAG,
        statement: Statement::IncomeStatement,
        declares: |value| parse_is_section_tag(value).is_some(),
        ignored_because: OFF_THE_INCOME_STATEMENT,
    },
    StatementTag {
        tag: IS_GROUP_TAG,
        statement: Statement::IncomeStatement,
        declares: non_empty,
        ignored_because: OFF_THE_INCOME_STATEMENT,
    },
    StatementTag {
        tag: BS_GROUP_TAG,
        statement: Statement::BalanceSheet,
        declares: non_empty,
        ignored_because: OFF_THE_BALANCE_SHEET,
    },
    StatementTag {
        tag: BS_TERM_TAG,
        statement: Statement::BalanceSheet,
        declares: |value| parse_bs_term_tag(value).is_some(),
        ignored_because: OFF_THE_BALANCE_SHEET,
    },
    // Any non-empty `cfsection:`, readable or not, as it always has been: an
    // unreadable one on a revenue account is wrong twice over, and says so.
    StatementTag {
        tag: CF_SECTION_TAG,
        statement: Statement::BalanceSheet,
        declares: non_empty,
        ignored_because: ONLY_THROUGH_NET_INCOME,
    },
    StatementTag {
        tag: CF_GROUP_TAG,
        statement: Statement::BalanceSheet,
        declares: non_empty,
        ignored_because: ONLY_THROUGH_NET_INCOME,
    },
];

/// The [`STATEMENT_TAGS`] `decl` itself declares (inherited ones are its
/// ancestor's finding), in table order.
fn declared_statement_tags(decl: &AccountDeclaration) -> impl Iterator<Item = &StatementTag> {
    STATEMENT_TAGS.iter().filter(|statement_tag| {
        decl.tags
            .iter()
            .any(|(key, value)| key == statement_tag.tag && (statement_tag.declares)(value))
    })
}

/// A statement-only tag on an account of the other statement, one warning per
/// tag, in declaration order and then [`STATEMENT_TAGS`] order.
///
/// The statement is the account's EFFECTIVE type's, so an untyped
/// `liabilities:deferred` is a balance-sheet account by name, and an account
/// with no resolvable type at all (an untyped parent over mixed children) is on
/// neither statement and never reported.
///
/// The usual case is a contra-asset tagged `issection:`/`isgroup:` to sit
/// beside the expense it offsets; showing it there once cancelled that expense
/// out of net income. Said, because the tag means the user expected the account
/// to be on that statement.
///
/// An account in `contradicted` is skipped: its type itself is the likelier
/// mistake, and [`TypeContradiction::diagnostic`] already names these tags as
/// part of saying so, so a second and third warning would only bury the one
/// that says what to change.
fn statement_tag_diagnostics(
    journal: &Journal,
    types: &AccountTypes,
    contradicted: &HashSet<&str>,
) -> Vec<WireDiagnostic> {
    journal
        .accounts
        .iter()
        .filter(|decl| !contradicted.contains(decl.name.0.as_str()))
        .filter_map(|decl| {
            // A tag on a parent stands for the accounts beneath it.
            types
                .resolve_group(&decl.name.0)
                .map(|ty| (decl, Statement::of(ty)))
        })
        .flat_map(|(decl, statement)| {
            declared_statement_tags(decl)
                .filter(move |statement_tag| statement_tag.statement != statement)
                .map(|statement_tag| WireDiagnostic {
                    txn_index: None,
                    account: Some(decl.name.0.clone()),
                    rule: "account-tag",
                    severity: DIAGNOSTIC_WARNING,
                    message: format!(
                        "account '{}' declares `{}:` but {}",
                        decl.name.0, statement_tag.tag, statement_tag.ignored_because
                    ),
                })
        })
        .collect()
}

/// An account whose declared `type:` is contradicted by its own name AND by a
/// second, independent signal — see [`type_contradiction`].
struct TypeContradiction<'a> {
    decl: &'a AccountDeclaration,
    /// The `type:` value as written.
    written: &'a str,
    /// The declared type, folded to its root.
    declared: AccountType,
    /// The root type the name and the corroborating signal agree on.
    expected: AccountType,
    /// True when every declared subaccount is of the `expected` root type.
    children_agree: bool,
    /// The tags `decl` carries that only `expected`'s statement reads.
    foreign_tags: Vec<&'static str>,
}

/// An `account` directive whose declared `type:` is probably a typo, or `None`.
///
/// The declared type is the product rule — accounts are classified by it, and
/// the name is only a fallback — so this never changes how the account is
/// classified. It is ADVISORY, and it fires only on a contradiction that two
/// independent signals agree on, because a declared type that disagrees with
/// the name alone is often deliberate.
///
/// # The rule
///
/// For a directive declaring a readable `type:` T (the type the account is
/// actually classified by), let N be the type its NAME infers
/// ([`infer_account_type`]: `assets:`, `liabilities:`, `equity:`, `income:` /
/// `revenues:`, `expenses:` roots). Subtypes fold into their root first
/// (`C`→`A`, `G`→`R`, `V`→`E`), so `type: C` under `assets:` is no conflict.
/// It warns when:
///
/// 1. N exists and differs from T, AND
/// 2. at least one of:
///    - (a) the account has subaccounts that declare their own `type:`, and
///      EVERY one of them is of type N; or
///    - (b) T and N are on different statements, and the directive itself
///      carries a tag only N's statement reads ([`STATEMENT_TAGS`]: an
///      `issection:`/`isgroup:` under a balance-sheet T, a
///      `bsgroup:`/`bsterm:`/`cfsection:`/`cfgroup:` under a P&L T).
///
/// # Examples
///
/// ```text
/// account expenses:ga        ; type:A, issection:opex   ← warns (1, 2a, 2b)
/// account expenses:ga:rent   ; type:X
///
/// account expenses:ga        ; type:A, isgroup:G&A      ← warns (1, 2b)
/// account liabilities:cards  ; type:A                   ← warns (1, 2a)
/// account liabilities:cards:visa ; type:L
///
/// account expenses:prepaid   ; type:A                   ← quiet: name only
/// account income:receivable  ; type:A, bsterm:current   ← quiet: the tag fits T
/// account assets:receivables ; type:A                   ← quiet: no conflict
/// account assets:bank        ; type:C                   ← quiet: C is an A
/// account expenses:prepaid   ; type:A                   ← quiet: children
/// account expenses:prepaid:rent ; type:A                ←   agree with T
/// account business           ; type:X                   ← quiet: no name type
/// account expenses           ; type:X                   ← quiet: mixed children
/// account expenses:prepaid   ; type:A                   ←   (and T == N anyway)
/// ```
///
/// A subaccount without its own `type:` is not a signal either way: it
/// inherits T, so it can neither confirm nor contradict it.
fn type_contradiction<'a>(
    decl: &'a AccountDeclaration,
    declared: &BTreeMap<String, AccountType>,
) -> Option<TypeContradiction<'a>> {
    let name = decl.name.0.as_str();
    // This directive's own readable `type:` — and only when it is the one the
    // account is classified by (a repeated directive may have been overruled).
    let (written, own) = decl
        .tags
        .iter()
        .find(|(key, _)| key == ACCOUNT_TYPE_TAG)
        .and_then(|(_, value)| parse_account_type_tag(value).map(|ty| (value.trim(), ty)))?;
    if declared.get(name) != Some(&own) {
        return None;
    }
    let declared_root = root_type(own);
    let expected = infer_account_type(name).map(root_type)?;
    if expected == declared_root {
        return None;
    }

    let mut children = declared_descendant_types(name, declared)
        .map(root_type)
        .peekable();
    let children_agree = children.peek().is_some() && children.all(|child| child == expected);

    let foreign_tags: Vec<&'static str> = if Statement::of(expected) == Statement::of(own) {
        Vec::new()
    } else {
        declared_statement_tags(decl)
            .filter(|statement_tag| statement_tag.statement == Statement::of(expected))
            .map(|statement_tag| statement_tag.tag)
            .collect()
    };

    (children_agree || !foreign_tags.is_empty()).then_some(TypeContradiction {
        decl,
        written,
        declared: declared_root,
        expected,
        children_agree,
        foreign_tags,
    })
}

/// The `type:` code to suggest for a root type.
fn type_code(root: AccountType) -> &'static str {
    match root {
        AccountType::Asset | AccountType::Cash => "A",
        AccountType::Liability => "L",
        AccountType::Equity | AccountType::Conversion => "E",
        AccountType::Revenue | AccountType::Gain => "R",
        AccountType::Expense => "X",
    }
}

/// A root type as a bare word: "asset", "liability", …
fn type_word(root: AccountType) -> &'static str {
    match root {
        AccountType::Asset | AccountType::Cash => "asset",
        AccountType::Liability => "liability",
        AccountType::Equity | AccountType::Conversion => "equity",
        AccountType::Revenue | AccountType::Gain => "revenue",
        AccountType::Expense => "expense",
    }
}

/// A root type as a noun phrase: "an asset", "a liability", …
fn type_noun(root: AccountType) -> &'static str {
    match root {
        AccountType::Asset | AccountType::Cash => "an asset",
        AccountType::Liability => "a liability",
        AccountType::Equity | AccountType::Conversion => "equity",
        AccountType::Revenue | AccountType::Gain => "revenue",
        AccountType::Expense => "an expense",
    }
}

/// `` `a:` `` / `` `a:` and `b:` `` / `` `a:`, `b:` and `c:` ``.
fn tag_list(tags: &[&str]) -> String {
    let quoted: Vec<String> = tags.iter().map(|tag| format!("`{tag}:`")).collect();
    match quoted.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        Some((only, _)) => only.clone(),
        None => String::new(),
    }
}

/// Where a directive was declared, as `file:line` with the BARE file name
/// (never a path — see [`WireJournalInfo`]'s `file`).
fn declared_at(decl: &AccountDeclaration) -> String {
    decl.source_file.file_name().map_or_else(
        || format!("line {}", decl.position.line),
        |file| format!("{}:{}", file.to_string_lossy(), decl.position.line),
    )
}

impl TypeContradiction<'_> {
    fn account(&self) -> &str {
        &self.decl.name.0
    }

    /// The warning: what was declared, the evidence against it, the suggested
    /// code, what the declared type is costing meanwhile, and where to fix it.
    fn diagnostic(&self) -> WireDiagnostic {
        let expected_noun = type_noun(self.expected);
        let mut evidence = vec![format!("its name reads as {expected_noun}")];
        if self.children_agree {
            evidence.push(format!(
                "its subaccounts are declared `type: {}` ({})",
                type_code(self.expected),
                type_word(self.expected)
            ));
        }
        if !self.foreign_tags.is_empty() {
            evidence.push(format!(
                "it carries {}, which only {} accounts use",
                tag_list(&self.foreign_tags),
                Statement::of(self.expected).adjective()
            ));
        }
        let evidence = match evidence.as_slice() {
            [only] => only.clone(),
            [first, second] => format!("{first} and {second}"),
            [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
            [] => String::new(),
        };
        let ignored = match self.foreign_tags.len() {
            0 => String::new(),
            1 => format!(", and {} is ignored", tag_list(&self.foreign_tags)),
            _ => format!(", and {} are ignored", tag_list(&self.foreign_tags)),
        };
        WireDiagnostic {
            txn_index: None,
            account: Some(self.account().to_string()),
            rule: "account-tag",
            severity: DIAGNOSTIC_WARNING,
            message: format!(
                "account '{}' is declared `type: {}` ({}), but {}. Did you mean `type: {}`? \
                 Accounts are classified by their declared type, so for now this account and \
                 any subaccount without its own `type:` count as {}{} (declared at {})",
                self.account(),
                self.written,
                type_word(self.declared),
                evidence,
                type_code(self.expected),
                type_noun(self.declared),
                ignored,
                declared_at(self.decl),
            ),
        }
    }
}

/// [`journal_to_tag_diagnostics`]' first half: closed-vocabulary values that
/// cannot be read.
fn unreadable_tag_diagnostics(journal: &Journal) -> Vec<WireDiagnostic> {
    journal
        .accounts
        .iter()
        .flat_map(|decl| {
            CLOSED_TAGS.iter().filter_map(move |closed| {
                decl.tags
                    .iter()
                    // First occurrence only: that is the one every reader takes,
                    // so it is the only one whose value actually decides
                    // anything.
                    .find(|(key, _)| key == closed.tag)
                    .map(|(_, value)| value.trim())
                    .filter(|value| !value.is_empty() && !(closed.recognizes)(value))
                    .map(|value| WireDiagnostic {
                        txn_index: None,
                        account: Some(decl.name.0.clone()),
                        rule: "account-tag",
                        severity: DIAGNOSTIC_WARNING,
                        // Two halves. The first is the sentence the old `400`
                        // carried, kept verbatim so moving the finding into the
                        // drawer lost nothing; the second says what ignoring the
                        // tag cost, which the `400` never had to because its own
                        // consequence was "no report at all".
                        message: format!(
                            "account '{}' declares `{}: {}`, which is not one of {}; \
                             the tag is ignored and {}",
                            decl.name.0, closed.tag, value, closed.codes, closed.consequence
                        ),
                    })
            })
        })
        .collect()
}

/// The as-of date the stock diagnostics are computed at: far enough in the
/// future to include the whole journal.
///
/// The TypeScript check rules this replaces valued at `today()`. A journal-wide
/// diagnostic must not, for three reasons:
///
/// 1. **It is cached.** The payload is built once per snapshot and served under
///    an `ETag` (see `Snapshot::from_journal`). A clock-dependent body silently
///    goes stale at midnight with nothing to invalidate it.
/// 2. **It must be reproducible.** Golden fixtures and the endpoint tests would
///    otherwise depend on the day they run.
/// 3. **It is the better answer.** A future-dated purchase with no cost
///    annotation is a data-entry mistake today, not one that starts mattering on
///    its settlement date. Hiding it until then is exactly the kind of finding a
///    checks drawer exists to surface early.
///
/// Comparisons against it are lexical on zero-padded ISO dates, the same
/// convention the rest of the engine uses.
const STOCK_DIAGNOSTICS_AS_OF: &str = "9999-12-31";

/// Rank a stock rule for report order, so the SPA drawer groups the three in a
/// stable, meaningful sequence rather than in symbol-major order.
fn stock_rule_rank(rule: &str) -> usize {
    DIAGNOSTIC_RULES
        .iter()
        .position(|known| *known == rule)
        .unwrap_or(usize::MAX)
}

/// The `rule` a holdings warning reports under. 1:1 with [`WarningKind`], which
/// is the mapping `HoldingsWarning`'s doc has always claimed.
fn stock_rule_of(kind: WarningKind) -> &'static str {
    match kind {
        WarningKind::MissingBasis => "stock-missing-basis",
        WarningKind::NegativeShares => "stock-negative",
        WarningKind::Unpriced => "stock-unpriced",
    }
}

/// The journal's stock findings — unknown cost basis, net-negative shares, and
/// unpriced positions — as diagnostics anchored to the transactions that caused
/// them.
///
/// This is the Rust half of DRY-1: the SPA used to recompute all three from its
/// own copy of the average-cost pools (`web/src/lib/holdings/engine.ts`), which
/// had drifted from this engine — most visibly on a stock split, where the two
/// pages reported opposite answers for the same journal. There is now one
/// engine, and the drawer reads it.
///
/// Scope is the WHOLE journal (every account, no `valueIn` override), matching
/// the unscoped rules this replaces; the as-of date is
/// [`STOCK_DIAGNOSTICS_AS_OF`]. A warning naming several transactions — a symbol
/// acquired cost-lessly more than once — becomes one diagnostic per transaction,
/// so every offending row is flagged. Output is ordered by rule, then symbol,
/// then transaction.
///
/// A holdings computation that overflows `i128` contributes nothing rather than
/// aborting the payload, exactly as the balance checks do: the journal must
/// always open.
#[must_use]
pub fn journal_to_stock_diagnostics(journal: &Journal) -> Vec<WireDiagnostic> {
    let scope = HoldingsScope {
        accounts: BTreeSet::new(),
        mode: ScopeMode::Include, // include + empty set = every account
        as_of: STOCK_DIAGNOSTICS_AS_OF.to_string(),
        gain_since: None,
        value_in: None,
        selection: Default::default(),
        return_income: Default::default(),
    };
    let Ok(report) = compute_holdings(
        &journal.transactions,
        &journal.prices,
        &journal.accounts,
        &journal.commodity_tags,
        &scope,
    ) else {
        return Vec::new();
    };

    // `Tindex` is 1-based file order; the wire wants a 0-based POSITION into the
    // transactions array as served. They differ whenever the journal was built
    // any way other than a single straight parse, so the map is built rather
    // than assumed.
    let positions: HashMap<u32, usize> = journal
        .transactions
        .iter()
        .enumerate()
        .map(|(position, txn)| (txn.index.0, position))
        .collect();

    let mut diagnostics: Vec<(usize, &str, WireDiagnostic)> = report
        .warnings
        .iter()
        .flat_map(|warning| {
            // An unanchored warning would vanish here rather than reach the
            // drawer, and nothing downstream could tell. `HoldingsWarning.txns`
            // is documented as never empty; this is what keeps that true.
            debug_assert!(
                !warning.txns.is_empty(),
                "holdings warning with no transaction to anchor to: {warning:?}"
            );
            let rule = stock_rule_of(warning.kind);
            let positions = &positions;
            warning.txns.iter().filter_map(move |txn| {
                positions.get(&txn.0).map(|&position| {
                    (
                        stock_rule_rank(rule),
                        warning.symbol.as_str(),
                        WireDiagnostic {
                            txn_index: Some(position),
                            account: None,
                            rule,
                            severity: DIAGNOSTIC_WARNING,
                            message: warning.message.clone(),
                        },
                    )
                })
            })
        })
        .collect();
    diagnostics.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(b.1))
            .then_with(|| a.2.txn_index.cmp(&b.2.txn_index))
    });
    diagnostics
        .into_iter()
        .map(|(_, _, diagnostic)| diagnostic)
        .collect()
}

/// Every diagnostic `/api/diagnostics` serves: the hledger-level errors from
/// [`journal_to_diagnostics`] first, then the unreadable account tags from
/// [`journal_to_tag_diagnostics`], then the stock warnings from
/// [`journal_to_stock_diagnostics`].
///
/// The errors lead deliberately. The SPA's drawer groups by rule in
/// FIRST-APPEARANCE order, so a journal that both fails to balance and holds an
/// unpriced security shows the balance failure at the top.
///
/// The tag pass sits BEFORE the stock pass and is independent of it. That
/// ordering is not cosmetic: a bad `holdings:` value used to make
/// `compute_holdings` fail, and [`journal_to_stock_diagnostics`] answers a
/// failure with an empty vector — so the one journal most in need of an
/// explanation got a drawer with nothing in it. The tags are now read straight
/// off the declarations, with no holdings computation in the path, so that
/// journal gets its `account-tag` warning whatever the stock pass does.
#[must_use]
pub fn journal_to_all_diagnostics(journal: &Journal) -> Vec<WireDiagnostic> {
    let mut all = journal_to_diagnostics(journal);
    all.extend(journal_to_assert_diagnostics(
        journal,
        &crate::assert_rules::today_utc(),
    ));
    all.extend(journal_to_parse_diagnostics(journal));
    all.extend(journal_to_auto_diagnostics(journal));
    all.extend(journal_to_tag_diagnostics(journal));
    all.extend(journal_to_saas_diagnostics(journal));
    all.extend(journal_to_stock_diagnostics(journal));
    all
}

/// [`journal_to_all_diagnostics`] as the `{"diagnostics": [...]}` payload. The
/// array is always present and is `[]` — never null, never absent — when the
/// journal is clean.
///
/// # Errors
/// Propagates any `serde_json` error (never expected for these records).
pub fn journal_to_diagnostics_value(
    journal: &Journal,
) -> Result<serde_json::Value, serde_json::Error> {
    Ok(serde_json::json!({
        "diagnostics": serde_json::to_value(journal_to_all_diagnostics(journal))?,
    }))
}

// ===========================================================================
// /version
// ===========================================================================

/// The `/version` payload: the emulated hledger version as a bare JSON string.
#[must_use]
pub fn version_value() -> serde_json::Value {
    serde_json::Value::String(HLEDGER_VERSION.to_string())
}

// ===========================================================================
// /api/journal
// ===========================================================================

/// The `/api/journal` payload: which journal the user is looking at, and the
/// whole-journal display metadata every screen needs without walking every
/// transaction.
///
/// A NATIVE route, so the field names are camelCase like the rest of the
/// `/api/*` wire.
///
/// `title` and `file` are nullable and independently so: a journal can be
/// titled with no file behind it (an in-memory journal that opens with a
/// comment) and a file can be there with nothing to call it. `null` is served
/// explicitly rather than the key being omitted, so the SPA never has to tell
/// "absent" from "unknown". The same holds for `firstDate`/`lastDate`, which
/// are `null` exactly when `txnCount` is 0.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireJournalInfo {
    /// The derived display title — see [`crate::title`] for how, and why.
    title: Option<String>,
    /// The BARE filename of the main journal file, never a path.
    file: Option<String>,
    /// The canonical display style per commodity declared by a `commodity` or
    /// `D` directive, keyed by symbol (a later declaration wins).
    ///
    /// Served here rather than folded into `/transactions`: hledger keeps each
    /// amount's as-written precision on that wire and applies the declared
    /// style only when it renders a report, so the SPA does the same.
    commodity_styles: BTreeMap<String, WireStyle>,
    /// The style reports format totals with, per posted commodity — see
    /// [`journal_meta::report_styles`] for the one rule. Same `astyle` shape
    /// as `commodityStyles`.
    report_styles: BTreeMap<String, WireStyle>,
    /// The journal's most-used commodity — see
    /// [`journal_meta::dominant_commodity`]. Never empty; `$` for an empty
    /// journal.
    dominant_commodity: String,
    /// The posted commodities that are money ([`Money::among`]), ascending:
    /// what a chart of one commodity leads with, as Home and Insights do.
    money: Vec<String>,
    /// How many transactions the journal holds (periodic `~` rules excluded).
    txn_count: usize,
    /// Earliest primary transaction date, `null` for an empty journal.
    first_date: Option<String>,
    /// Latest primary transaction date, `null` for an empty journal.
    last_date: Option<String>,
    /// Every account `/accountnames` lists, with its resolved type and
    /// balance-sheet term — see [`account_classes`](crate::reports::account_classes).
    accounts: BTreeMap<String, WireAccountClass>,
    /// Every account closed by a `closed:` date (its own or a
    /// parent's), with that date — what the pickers hide after it. Left out
    /// when no account is closed.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    closed_accounts: BTreeMap<String, String>,
    /// Some account has been matched to a statement, so a change has to be
    /// checked against it before it is saved. Left out when none has.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    reconciled: bool,
}

/// One account's classification on `/api/journal`'s `accounts`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireAccountClass {
    /// `"asset" | "liability" | "equity" | "revenue" | "expense" | "cash" |
    /// "conversion" | "gain"`, or `null` when untyped.
    #[serde(rename = "type")]
    account_type: Option<&'static str>,
    /// The type came from a `type:` declaration on the account or an ancestor.
    type_declared: bool,
    /// `"current" | "noncurrent"`, or `null` when undeclared and not guessed.
    term: Option<&'static str>,
    /// `term` is a name-heuristic guess, not a tag.
    term_guessed: bool,
}

impl From<&AccountClass> for WireAccountClass {
    fn from(class: &AccountClass) -> Self {
        Self {
            account_type: class.account_type.map(AccountType::code),
            type_declared: class.type_declared,
            term: class.term.map(BsTerm::code),
            term_guessed: class.term_guessed,
        }
    }
}

/// The open journal's derived title, the bare name of its main file, its
/// declared commodity styles, and its whole-journal display metadata.
///
/// No filesystem access. Two passes over the postings (styles, dominant
/// commodity) and one over the account names — cheap beside the snapshot's
/// other payloads, and paid once per snapshot rather than per request.
#[must_use]
pub fn journal_to_info(journal: &Journal) -> WireJournalInfo {
    let span = journal_meta::date_span(journal);
    // Every posted commodity's style, and so the commodities `money` picks from.
    let report_styles = journal_meta::report_styles(journal);
    // One `/accountnames` pass shared by `accounts` and `closedAccounts`.
    let names = journal_to_accountnames(journal);
    WireJournalInfo {
        title: journal_title(journal),
        file: main_file_name(journal),
        commodity_styles: journal
            .commodity_styles
            .iter()
            .map(|(commodity, style)| (commodity.0.clone(), style_to_wire(style)))
            .collect(),
        report_styles: report_styles
            .iter()
            .map(|(commodity, style)| (commodity.0.clone(), style_to_wire(style)))
            .collect(),
        dominant_commodity: journal_meta::dominant_commodity(journal),
        money: Money::among(journal, report_styles.keys())
            .into_iter()
            .map(|commodity| commodity.0)
            .collect(),
        txn_count: journal.transactions.len(),
        first_date: span.map(|(first, _)| first.to_string()),
        last_date: span.map(|(_, last)| last.to_string()),
        accounts: account_classes_among(journal, &names)
            .iter()
            .map(|(name, class)| (name.clone(), WireAccountClass::from(class)))
            .collect(),
        closed_accounts: crate::accounts::closed::closed_among(
            &crate::accounts::closed::declared_closed(&journal.accounts),
            &names,
        ),
        reconciled: !crate::reconcile::Checkpoints::find(journal)
            .all()
            .is_empty(),
    }
}

// ===========================================================================
// /accountnames
// ===========================================================================

/// Every real account name — the union of accounts named in postings, accounts
/// named in `account` directives, and all of their implied ancestors — sorted
/// lexically. The synthetic root is not a real account and is excluded.
#[must_use]
pub fn journal_to_accountnames(journal: &Journal) -> Vec<String> {
    // Distinct accounts FIRST: a journal posts to a few hundred names across
    // hundreds of thousands of postings, and expanding every posting's
    // ancestors (one `String` per segment) was 1.5 million allocations at 200k
    // transactions for the same few hundred answers.
    let mut distinct = posted_accounts(journal);
    distinct.extend(journal.accounts.iter().map(|declaration| &declaration.name));
    self_and_ancestors_sorted(distinct).into_iter().collect()
}

/// Every distinct account the journal's postings name, borrowed — the small
/// set the account payloads expand, instead of one ancestor walk per posting.
fn posted_accounts(journal: &Journal) -> HashSet<&AccountName> {
    journal
        .transactions
        .iter()
        .flat_map(|transaction| &transaction.postings)
        .map(|posting| &posting.account)
        .collect()
}

/// `accounts` and all of their ancestors, deduped and in lexical order.
fn self_and_ancestors_sorted<'a>(
    accounts: impl IntoIterator<Item = &'a AccountName>,
) -> BTreeSet<String> {
    accounts
        .into_iter()
        .flat_map(AccountName::self_and_ancestors)
        .collect()
}

/// [`journal_to_accountnames`] as a JSON array value.
///
/// # Errors
/// Propagates any `serde_json` error (never expected for these string arrays).
pub fn journal_to_accountnames_value(
    journal: &Journal,
) -> Result<serde_json::Value, serde_json::Error> {
    serde_json::to_value(journal_to_accountnames(journal))
}

// ===========================================================================
// /commodities
// ===========================================================================

/// Every commodity symbol appearing in an amount (including nested costs), a
/// balance assertion, a `commodity` directive, or a price directive — sorted
/// lexically (so `"$"` precedes the alphabetic symbols).
#[must_use]
pub fn journal_to_commodities(journal: &Journal) -> Vec<String> {
    // Borrowed and deduped FIRST: a journal writes a few dozen symbols across
    // hundreds of thousands of amounts, so only the distinct ones are copied.
    let from_directives = journal
        .commodity_styles
        .iter()
        .map(|(commodity, _)| commodity.0.as_str());
    let from_amounts = journal
        .transactions
        .iter()
        .flat_map(|transaction| &transaction.postings)
        .flat_map(|posting| {
            posting
                .amounts
                .iter()
                .chain(posting.balance_assertion.as_ref().map(|a| &a.amount))
        })
        .flat_map(amount_commodities);
    // Every commodity on either side of a price: the table already holds
    // them deduplicated, so this never walks the prices themselves.
    let from_prices = journal
        .prices
        .commodities()
        .iter()
        .map(|commodity| commodity.0.as_str());
    let distinct: HashSet<&str> = from_directives
        .chain(from_amounts)
        .chain(from_prices)
        .collect();
    // `&str` sorts exactly as `String` does, so the order is unchanged.
    distinct
        .into_iter()
        .collect::<BTreeSet<&str>>()
        .into_iter()
        .map(str::to_string)
        .collect()
}

/// [`journal_to_commodities`] as a JSON array value.
///
/// # Errors
/// Propagates any `serde_json` error (never expected for these string arrays).
pub fn journal_to_commodities_value(
    journal: &Journal,
) -> Result<serde_json::Value, serde_json::Error> {
    serde_json::to_value(journal_to_commodities(journal))
}

/// An amount's own commodity plus every commodity nested in its cost chain.
fn amount_commodities(amount: &Amount) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(amount), |amount| {
        amount.effective_cost().map(|cost| cost.amount)
    })
    .map(|amount| amount.commodity.0.as_str())
}

// ===========================================================================
// /prices
// ===========================================================================

/// A serialized `MarketPrice` (hledger's `/prices` element). `mprate` is a bare
/// quantity — no `astyle`, matching the 1.52 snapshot.
#[derive(Debug, Serialize)]
pub struct WireMarketPrice {
    mpdate: String,
    mpfrom: String,
    mprate: WireQuantity,
    mpto: String,
}

/// The `P` price directives in file order as hledger `MarketPrice` records.
#[must_use]
pub fn journal_to_prices(journal: &Journal) -> Vec<WireMarketPrice> {
    journal.prices.iter().map(price_to_wire).collect()
}

/// [`journal_to_prices`] as a JSON array value.
///
/// # Errors
/// Propagates any `serde_json` error (never expected for finite input).
pub fn journal_to_prices_value(journal: &Journal) -> Result<serde_json::Value, serde_json::Error> {
    serde_json::to_value(journal_to_prices(journal))
}

fn price_to_wire(price: crate::price_table::PriceRef<'_>) -> WireMarketPrice {
    let quantity = price.quantity();
    WireMarketPrice {
        mpdate: price.date().to_string(),
        // `P DATE FROM PRICE` prices commodity FROM in the price's commodity.
        mpfrom: price.commodity().0.clone(),
        mprate: WireQuantity {
            decimal_mantissa: quantity.mantissa,
            decimal_places: quantity.places,
            floating_point: quantity.floating_point(),
        },
        mpto: price.target().0.clone(),
    }
}

// ===========================================================================
// /accounts
// ===========================================================================

/// A serialized account-tree node. The SPA reads only `aname` and
/// `adeclarationinfo.aditags`; the remaining fields are reproduced for wire
/// fidelity except `adata`, whose real balances are deferred.
#[derive(Debug, Serialize)]
pub struct WireAccount {
    aname: String,
    adeclarationinfo: Option<WireDeclarationInfo>,
    aparent_: String,
    asubs_: Vec<String>,
    asubs: Vec<serde_json::Value>,
    aboring: bool,
    adata: WireAccountData,
}

/// A serialized `account` declaration (hledger's `adeclarationinfo`).
#[derive(Debug, Serialize)]
pub struct WireDeclarationInfo {
    adicomment: String,
    adideclarationorder: u32,
    adisourcepos: WirePos,
    aditags: Vec<(String, String)>,
}

/// A serialized per-account balance tree (`adata`).
#[derive(Debug, Serialize)]
pub struct WireAccountData {
    pdperiods: Vec<(String, WireBalanceData)>,
    pdpre: WireBalanceData,
}

/// A serialized single-period balance bucket.
#[derive(Debug, Serialize)]
pub struct WireBalanceData {
    bdexcludingsubs: Vec<serde_json::Value>,
    bdincludingsubs: Vec<serde_json::Value>,
    bdnumpostings: u32,
}

impl WireBalanceData {
    fn empty() -> Self {
        Self {
            bdexcludingsubs: Vec::new(),
            bdincludingsubs: Vec::new(),
            bdnumpostings: 0,
        }
    }
}

/// TODO: replace this structurally-valid EMPTY balance tree with the
/// real running balances (`bdexcludingsubs`/`bdincludingsubs`/`bdnumpostings`)
/// once the report engine lands. `adata` is deliberately EXCLUDED from the
/// `/accounts` parity test for exactly this reason.
fn empty_account_data() -> WireAccountData {
    WireAccountData {
        pdperiods: vec![(ALL_TIME_PERIOD.to_string(), WireBalanceData::empty())],
        pdpre: WireBalanceData::empty(),
    }
}

/// Borrowed lookups shared across the recursive account-tree walk.
struct AccountContext<'a> {
    /// Parent name (`"root"` for top-level) → lexically-sorted child full names.
    children: &'a BTreeMap<String, Vec<String>>,
    /// Account name → (1-based file-order declaration index, its declaration).
    declared: &'a HashMap<&'a str, (u32, &'a AccountDeclaration)>,
    /// Resolves each declaration's file to its `adisourcepos.sourceName`.
    source_names: SourceNames<'a>,
}

/// The `/accounts` tree: one node per posting-referenced account plus all of its
/// ancestors, plus the synthetic `root`, in a pre-order depth-first walk (root
/// first, each account before its lexically-sorted children).
///
/// This set matches hledger's `/accounts` — it is built from postings only, so a
/// declared-but-never-posted leaf is absent here even though `/accountnames`
/// still lists it.
#[must_use]
pub fn journal_to_accounts(journal: &Journal) -> Vec<WireAccount> {
    let names = self_and_ancestors_sorted(posted_accounts(journal));

    // Iterating `names` in lexical order keeps each child list sorted.
    let children = names
        .iter()
        .fold(BTreeMap::<String, Vec<String>>::new(), |mut map, name| {
            map.entry(parent_name(name)).or_default().push(name.clone());
            map
        });

    let declared: HashMap<&str, (u32, &AccountDeclaration)> = journal
        .accounts
        .iter()
        .enumerate()
        .map(|(index, declaration)| (declaration.name.0.as_str(), (to_order(index), declaration)))
        .collect();

    let context = AccountContext {
        children: &children,
        declared: &declared,
        source_names: SourceNames::new(journal),
    };
    walk_account(ACCOUNT_ROOT, &context)
}

/// [`journal_to_accounts`] as a JSON array value.
///
/// # Errors
/// Propagates any `serde_json` error (never expected for finite input).
pub fn journal_to_accounts_value(
    journal: &Journal,
) -> Result<serde_json::Value, serde_json::Error> {
    serde_json::to_value(journal_to_accounts(journal))
}

/// Pre-order DFS: this account's node followed by its children's subtrees.
fn walk_account(name: &str, context: &AccountContext) -> Vec<WireAccount> {
    let descendants = context
        .children
        .get(name)
        .into_iter()
        .flatten()
        .flat_map(|child| walk_account(child, context));
    std::iter::once(build_account_node(name, context))
        .chain(descendants)
        .collect()
}

fn build_account_node(name: &str, context: &AccountContext) -> WireAccount {
    let is_root = name == ACCOUNT_ROOT;
    let declaration = if is_root {
        None
    } else {
        context
            .declared
            .get(name)
            .map(|(order, declaration)| WireDeclarationInfo {
                adicomment: declaration.comment.clone(),
                adideclarationorder: *order,
                adisourcepos: pos_to_wire(
                    declaration.position,
                    &context.source_names.of(&declaration.source_file),
                ),
                aditags: declaration.tags.clone(),
            })
    };
    WireAccount {
        aname: name.to_string(),
        adeclarationinfo: declaration,
        aparent_: if is_root {
            String::new()
        } else {
            parent_name(name)
        },
        asubs_: context.children.get(name).cloned().unwrap_or_default(),
        asubs: Vec::new(),
        aboring: false,
        adata: empty_account_data(),
    }
}

/// The parent of a colon-delimited account name, or `"root"` for a top-level
/// account.
fn parent_name(name: &str) -> String {
    match name.rsplit_once(':') {
        Some((parent, _)) => parent.to_string(),
        None => ACCOUNT_ROOT.to_string(),
    }
}

/// A 0-based declaration index as hledger's 1-based `adideclarationorder`.
fn to_order(index: usize) -> u32 {
    u32::try_from(index + 1).unwrap_or(u32::MAX)
}
