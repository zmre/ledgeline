//! The transaction edit and review wire: what a client sends to add, replace or
//! batch-edit a transaction, what the review screens serve back, and the
//! checks and builders between the two.
//!
//! Shared by Ledgeline's transaction and review routes and by the import
//! pipeline's review step ([`crate::import`]), whose overrides are the same ops
//! aimed at a staged transaction, and whose commit applies the same batch edits.
//! Every refusal is an [`ImportError`], which a host maps to its own answer.

use crate::decimal::MAX_PARSE_PLACES;
use crate::edit::InsertPosition;
use crate::import::ImportError;
use crate::journal_text;
use crate::model::{
    AccountName, Amount, AmountStyle, BalanceAssertion, Commodity, CommoditySide, Cost, CostKind,
    Journal, Lot, Posting, PostingType, SourcePos, Status, Tindex, Transaction,
};
use crate::periodic::MAX_ACCOUNT_BYTES;
use crate::review::{ReviewIndex, ReviewState, Suggestion, SuggestionSource};
use crate::view::rows::Row;
use crate::{Dec, EditError, EditOp, Fingerprint};
use serde::{Deserialize, Serialize};

// ===========================================================================
// Decimals
// ===========================================================================

/// An exact decimal on the wire: `mantissa / 10^places`.
///
/// This is the ONE `Dec` → wire encoding of Ledgeline's report and edit
/// routes (the reports' mixed amounts, the edit responses, a suggestion's
/// recurring amount), so the read and write wires cannot describe a decimal
/// differently.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireDec {
    /// STRING-encoded significand (see the module doc): computed values can
    /// exceed the JS safe-integer range, so a JSON number would lose precision.
    mantissa: String,
    places: u32,
}

impl From<Dec> for WireDec {
    fn from(dec: Dec) -> Self {
        Self {
            mantissa: dec.mantissa.to_string(),
            places: dec.places,
        }
    }
}

// ===========================================================================
// Request bodies: add and replace
// ===========================================================================

/// An exact decimal on the wire: `mantissa / 10^places`, mantissa STRING-encoded.
///
/// Public for Ledgeline's budget routes, which take the same shape for a
/// budget goal and must reject the same absurd values through the same
/// [`dec_from_wire`].
#[derive(Deserialize)]
pub struct WireDecIn {
    pub mantissa: String,
    pub places: u32,
}

/// A bare commodity + quantity, with no cost of its own: the priced side of a
/// cost annotation, and the asserted side of a balance assertion.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PricedAmountIn {
    pub commodity: String,
    pub quantity: WireDecIn,
}

/// A `=` / `==` / `=*` / `==*` balance assertion on a posting — the
/// reconciliation anchor that pins an account's running balance at that point.
///
/// The two flags pick the operator, exactly as the model stores them: `total`
/// asserts the account holds ONLY this commodity (`==`), `inclusive` includes
/// subaccounts (`=*`). Both default to `false`, i.e. a plain `=`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BalanceAssertionIn {
    pub amount: PricedAmountIn,
    #[serde(default)]
    pub inclusive: bool,
    #[serde(default)]
    pub total: bool,
}

/// Real / unbalanced-virtual / balanced-virtual on the wire (hledger's `ptype`).
///
/// The spellings are exactly the ones this module SERIALIZES (see Ledgeline's `ptype_str`),
/// so a posting the API handed out round-trips straight back through it. An
/// unrecognized value is rejected by serde as an unknown variant, which the
/// handlers surface as a `400` — never a silent fallback to `Regular`, which is
/// what DL-2 was: a `[budget:env]` envelope posting quietly rewritten as a real
/// one, moving money onto the balance sheet that was never there.
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub enum PostingTypeIn {
    Regular,
    Virtual,
    BalancedVirtual,
}

impl From<PostingTypeIn> for PostingType {
    fn from(ptype: PostingTypeIn) -> Self {
        match ptype {
            PostingTypeIn::Regular => PostingType::Regular,
            PostingTypeIn::Virtual => PostingType::Virtual,
            PostingTypeIn::BalancedVirtual => PostingType::BalancedVirtual,
        }
    }
}

/// A `@`/`@@` cost annotation on a posting amount.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostIn {
    pub kind: CostKindIn,
    pub amount: PricedAmountIn,
}

/// A single-commodity posting amount, optionally with a cost.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AmountIn {
    pub commodity: String,
    pub quantity: WireDecIn,
    #[serde(default)]
    pub cost: Option<CostIn>,
    /// The amount's lot, as the user left it: date, label and
    /// cost, every part optional (`{}` is a lot with none). Written in the
    /// least syntax that holds it, or exactly as the file had it when it is
    /// unchanged ([`crate::lot_writer::settle_lots`]). Read only
    /// with the request's `lotsAsSent`; without it, a replace keeps each lot
    /// the file writes, as before.
    #[serde(default)]
    pub lot: Option<AmountLotIn>,
}

/// A lot annotation on the wire ([`AmountIn::lot`]).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AmountLotIn {
    #[serde(default)]
    pub date: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub cost: Option<CostIn>,
}

/// One posting: an account and an optional amount. No `amount` marks the elided
/// leg whose value the parser infers from the balance. An optional `comment`
/// carries a same-line posting comment (so a full replace round-trips it).
///
/// `type` and `balanceAssertion` exist so a REPLACE cannot silently destroy
/// either (DL-2). Both are optional for backwards compatibility, but "absent"
/// means "this posting has none" — so a client that reads a transaction and
/// writes it back MUST echo them, exactly as it already echoes `comment`. The
/// SPA does this in `editMapping.ts`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostingIn {
    pub account: String,
    #[serde(default)]
    pub status: Option<StatusIn>,
    #[serde(default)]
    pub amount: Option<AmountIn>,
    #[serde(default)]
    pub comment: Option<String>,
    /// Real / virtual `(a)` / balanced-virtual `[a]`; absent = `regular`.
    #[serde(default, rename = "type")]
    pub ptype: Option<PostingTypeIn>,
    /// The `= AMOUNT` reconciliation anchor; absent = no assertion.
    #[serde(default)]
    pub balance_assertion: Option<BalanceAssertionIn>,
    /// Present only on a posting an `=` rule GENERATED, echoed from the row
    /// it was read from (`RowPosting.generated`). Never written: a body that
    /// carries one is refused with a `409` naming the rule, because writing it would turn the rule's output into a real
    /// posting the rule then adds to a second time.
    #[serde(default)]
    pub generated: Option<GeneratedIn>,
    /// Echoed from the row's lot info (`RowPosting.lot`). A
    /// posting lot tracking generated (`generated: true`: an inferred gain
    /// leg, a transfer fee's split) is dropped from a replace: hledger 2
    /// infers it again on every read, so writing it would freeze it.
    #[serde(default)]
    pub lot: Option<LotIn>,
}

/// The lot info a posting carries on the read side.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LotIn {
    #[serde(default)]
    pub generated: bool,
}

/// The rule reference a generated posting carries on the read side.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedIn {
    #[serde(default)]
    pub query: Option<String>,
}

/// The `POST /api/transactions` (add) and `PUT /api/transactions/{index}`
/// (full replace) request body. The optional `comment` (transaction-level) and
/// per-posting `comment` let a replace round-trip comments; `POST` clients that
/// omit them add a comment-free transaction (unchanged behavior).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddRequest {
    pub date: String,
    #[serde(default)]
    pub date2: Option<String>,
    #[serde(default)]
    pub status: Option<StatusIn>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub comment: Option<String>,
    pub postings: Vec<PostingIn>,
    #[serde(default)]
    pub position: Option<PositionIn>,
    /// The client states every lot: each amount's `lot` is
    /// what it wants, and an amount without one has none. Without it the
    /// body's lots are ignored and a replace puts back each lot the file
    /// writes (a client that predates lot editing cannot lose one).
    #[serde(default)]
    pub lots_as_sent: bool,
}

impl AddRequest {
    /// Whether the client states every lot ([`Self::lots_as_sent`]).
    pub fn lots_as_sent(&self) -> bool {
        self.lots_as_sent
    }
}

impl AddRequest {
    /// The insert position, defaulting to `DateOrdered` (place the row next to its
    /// chronological neighbors, across `include`d files) when the request omits a
    /// position. `Append` remains available for callers that ask for it explicitly.
    #[must_use]
    pub fn insert_position(&self) -> InsertPosition {
        match self.position {
            Some(PositionIn::Append) => InsertPosition::Append,
            Some(PositionIn::DateOrdered) | None => InsertPosition::DateOrdered,
        }
    }
}

/// Transaction clearing status on the wire.
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum StatusIn {
    Cleared,
    Pending,
    Unmarked,
}

impl From<StatusIn> for Status {
    fn from(status: StatusIn) -> Self {
        match status {
            StatusIn::Cleared => Status::Cleared,
            StatusIn::Pending => Status::Pending,
            StatusIn::Unmarked => Status::Unmarked,
        }
    }
}

/// Cost kind on the wire (`@` unit vs `@@` total).
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum CostKindIn {
    Unit,
    Total,
}

impl From<CostKindIn> for CostKind {
    fn from(kind: CostKindIn) -> Self {
        match kind {
            CostKindIn::Unit => CostKind::Unit,
            CostKindIn::Total => CostKind::Total,
        }
    }
}

/// Where to place the new transaction.
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub enum PositionIn {
    Append,
    DateOrdered,
}

/// A `409` for a full replace that carries a posting an `=` rule generated.
pub fn refuse_generated(request: &AddRequest) -> Result<(), ImportError> {
    match request
        .postings
        .iter()
        .find_map(|posting| posting.generated.as_ref())
    {
        Some(generated) => Err(generated_conflict(generated.query.as_deref())),
        None => Ok(()),
    }
}

/// The `409` for an edit that reaches a generated posting: it names the rule,
/// and where the edit belongs instead.
pub fn generated_conflict(query: Option<&str>) -> ImportError {
    let rule = query.map_or_else(
        || "an automatic posting rule".to_string(),
        |query| format!("the automatic posting rule `= {query}`"),
    );
    ImportError::Conflict(format!(
        "That posting is generated by {rule}, not written in the journal. \
         Edit the rule in Settings › Automatic postings instead."
    ))
}

/// The `409` for an edit that reaches a posting hledger 2's lot tracking
/// generated: it is re-inferred on every read, never written.
pub fn lots_generated_conflict() -> ImportError {
    ImportError::Conflict(
        "That posting is generated by lot tracking (an inferred realised gain, or the fee part \
         of a lot transfer), not written in the journal. Edit the lot postings it comes from \
         instead."
            .to_string(),
    )
}

pub const MAX_DATE_BYTES: usize = 32;

pub const MAX_CODE_BYTES: usize = 256;

pub const MAX_DESCRIPTION_BYTES: usize = 1024;

pub const MAX_COMMENT_BYTES: usize = 4096;

const MAX_COMMODITY_BYTES: usize = 128;

/// The ASCII control characters a field may carry, beyond none at all.
pub const NONE: &[char] = &[];

/// A tab is inert inside a description or code: it cannot end the line.
pub const TAB: &[char] = &['\t'];

/// A comment may also span lines: the model joins a multi-line comment's lines
/// with `\n` (the read API hands that back, and the edit popup echoes it), and
/// the writer renders each line as its own indented `; …` line.
pub const COMMENT: &[char] = &['\t', '\n'];

/// No ASCII control character outside `allowed`, and no more than `cap` bytes.
///
/// Every other write path (account directives, budget rules, aliases, rules
/// files) refuses control characters in what it writes; the transaction routes
/// did not. A `\n` in a field that renders onto one journal line is how a
/// second, top-level line gets smuggled in — `alias /.*/=expenses:junk` or a
/// `P` price directive — and the post-edit guards compare the transaction, not
/// the lines around it. `\r` goes with it (a lone one is invisible damage), as
/// does the rest of the control range, which has no meaning in a journal.
pub fn check_text(
    what: &str,
    value: &str,
    cap: usize,
    allowed: &[char],
) -> Result<(), ImportError> {
    if let Some(control) = crate::text::first_ascii_control(value, allowed) {
        return Err(ImportError::BadRequest(format!(
            "{what} may not contain the control character {control:?}"
        )));
    }
    if value.len() > cap {
        return Err(ImportError::BadRequest(format!(
            "{what} is {} bytes; the limit is {cap}",
            value.len()
        )));
    }
    Ok(())
}

pub fn build_transaction(
    journal: &Journal,
    request: &AddRequest,
) -> Result<Transaction, ImportError> {
    if request.date.trim().is_empty() {
        return Err(ImportError::BadRequest(
            "a transaction needs a date".to_string(),
        ));
    }
    check_text("a date", &request.date, MAX_DATE_BYTES, NONE)?;
    if let Some(date2) = &request.date2 {
        check_text("a secondary date", date2, MAX_DATE_BYTES, NONE)?;
    }
    if let Some(code) = &request.code {
        check_text("a code", code, MAX_CODE_BYTES, TAB)?;
    }
    if let Some(description) = &request.description {
        check_text("a description", description, MAX_DESCRIPTION_BYTES, TAB)?;
    }
    if let Some(comment) = &request.comment {
        check_text("a comment", comment, MAX_COMMENT_BYTES, COMMENT)?;
    }
    if request.postings.is_empty() {
        return Err(ImportError::BadRequest(
            "a transaction needs at least one posting".to_string(),
        ));
    }
    let postings = request
        .postings
        .iter()
        .filter(|posting| !posting.lot.as_ref().is_some_and(|lot| lot.generated))
        .map(|posting| build_posting(journal, posting, &request.date, request.lots_as_sent))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Transaction {
        account_prefix: None,
        // Placeholder; the editor reassigns file-order indices on reparse.
        index: Tindex(0),
        date: request.date.clone(),
        // A blank/whitespace `date2` means "no secondary date"; otherwise store the
        // trimmed value so `format_header` emits `DATE=DATE2` cleanly.
        date2: request
            .date2
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        status: request.status.map_or(Status::Unmarked, Status::from),
        code: request.code.clone().unwrap_or_default(),
        description: request.description.clone().unwrap_or_default(),
        comment: comment_string(request.comment.as_deref()),
        preceding_comment: String::new(),
        tags: Vec::new(),
        postings,
        // Placeholder; recomputed on reparse.
        source_span: (
            SourcePos { line: 1, column: 1 },
            SourcePos { line: 1, column: 1 },
        ),
        // Placeholder; the editor assigns the file the transaction lands in.
        source_file: std::path::PathBuf::new(),
    })
}

fn build_posting(
    journal: &Journal,
    input: &PostingIn,
    txn_date: &str,
    lots_as_sent: bool,
) -> Result<Posting, ImportError> {
    if input.account.trim().is_empty() {
        return Err(ImportError::BadRequest(
            "a posting needs an account".to_string(),
        ));
    }
    check_text("an account name", &input.account, MAX_ACCOUNT_BYTES, NONE)?;
    if let Some(comment) = &input.comment {
        check_text("a comment", comment, MAX_COMMENT_BYTES, COMMENT)?;
    }
    let amounts = match &input.amount {
        Some(amount) => vec![build_amount(journal, amount, lots_as_sent)?],
        None => Vec::new(),
    };
    let balance_assertion = input
        .balance_assertion
        .as_ref()
        .map(|assertion| build_assertion(journal, assertion, &input.account))
        .transpose()?;
    let comment = comment_string(input.comment.as_deref());
    // A `date:` tag or `[12/31]` typed into the comment dates the posting.
    let (date, date2) = journal_text::posting_dates(&comment, txn_date);
    Ok(Posting {
        account_as_written: None,
        status: input.status.map_or(Status::Unmarked, Status::from),
        ptype: input.ptype.map_or(PostingType::Regular, PostingType::from),
        account: AccountName(input.account.clone()),
        amounts,
        balance_assertion,
        date,
        date2,
        comment,
        tags: Vec::new(),
        generated: None,
        elided: false,
        lot: None,
        lot_marks: crate::model::LotMarks::default(),
    })
}

/// Build a [`BalanceAssertion`] from the wire, refusing the two shapes the
/// journal must never be asked to hold (DL-2's "do not let a malformed
/// assertion reach the core").
///
/// * **A blank commodity** in a journal with a `D` default-commodity directive
///   would render as a BARE asserted number (`= 99.00`), which re-reads under
///   that directive as a *different* commodity. That is a silent change of
///   which balance is being anchored, and the round-trip guard cannot see it as
///   one because the text it wrote is the text it reads back. Without a `D`, a
///   bare number is the empty commodity it was sent as — the one books written
///   in bare numbers (`2,500.00`) keep every balance in — so it is accepted.
///
/// An assertion on a posting with NO amount (`assets:cash  = $99.00`, the
/// reconcile-to-statement idiom) is accepted: the formatter writes it after
/// the bare account, and the round-trip guard compares it. That used to be
/// refused, back when the formatter dropped it; since the SPA leaves an elided
/// leg blank, it is how such a leg round-trips.
fn build_assertion(
    journal: &Journal,
    input: &BalanceAssertionIn,
    account: &str,
) -> Result<BalanceAssertion, ImportError> {
    let bare_means_other = journal
        .default_commodity
        .as_ref()
        .is_some_and(|default| !default.0.is_empty());
    if input.amount.commodity.trim().is_empty() && bare_means_other {
        return Err(ImportError::BadRequest(format!(
            "the balance assertion on '{account}' needs a commodity: a bare asserted number \
             would re-read as the journal's default commodity (its `D` directive)"
        )));
    }
    Ok(BalanceAssertion {
        amount: build_priced_amount(journal, &input.amount)?,
        inclusive: input.inclusive,
        total: input.total,
        // Placeholder; the reparse recomputes it, like the transaction's own span.
        position: SourcePos { line: 1, column: 1 },
    })
}

/// Normalize an optional wire comment into the model's stored form: the text
/// with a single trailing newline (matching the parser's `build_comment`), or
/// empty when absent or blank. The formatter re-adds the `  ; ` prefix and
/// trims each line.
///
/// Only the END is trimmed. The model's first line is the same-line comment,
/// so a comment that starts with a line break (`"\nid:7"`, what the read API
/// serves for a comment written on its own `;` line) must keep it, or a
/// re-render would hoist that line onto the header or posting line.
fn comment_string(raw: Option<&str>) -> String {
    match raw {
        Some(text) if !text.trim().is_empty() => format!("{}\n", text.trim_end()),
        _ => String::new(),
    }
}

fn build_amount(
    journal: &Journal,
    input: &AmountIn,
    lots_as_sent: bool,
) -> Result<Amount, ImportError> {
    check_text("a commodity", &input.commodity, MAX_COMMODITY_BYTES, NONE)?;
    let commodity = Commodity(input.commodity.clone());
    let quantity = dec_from_wire(&input.quantity)?;
    let style = infer_style(journal, &commodity, quantity.places);
    let cost = match &input.cost {
        Some(cost) => Some(Box::new(build_cost(journal, cost)?)),
        None => None,
    };
    let mut amount = Amount {
        commodity_as_written: None,
        commodity,
        quantity,
        style,
        cost,
        lot: None,
    };
    // Without `lotsAsSent` the body's lots are not read: a replace puts the
    // existing lot back on a posting sent without one, and drops the `@` the
    // client derived from it (`edit::restore_lots`); a lot it cannot pair up
    // is refused.
    if lots_as_sent && let Some(lot) = &input.lot {
        amount.lot = Some(Box::new(build_lot(journal, lot, &amount)?));
    }
    Ok(amount)
}

/// A lot from the wire ([`AmountLotIn`]), checked by
/// [`crate::lot_writer::described_lot`].
fn build_lot(journal: &Journal, input: &AmountLotIn, units: &Amount) -> Result<Lot, ImportError> {
    let blank = |value: &Option<String>| {
        value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    if let Some(label) = &input.label {
        check_text("a lot label", label, MAX_DESCRIPTION_BYTES, NONE)?;
    }
    let cost = input
        .cost
        .as_ref()
        .map(|cost| {
            build_priced_amount(journal, &cost.amount).map(|amount| (cost.kind.into(), amount))
        })
        .transpose()?;
    crate::lot_writer::described_lot(
        blank(&input.date),
        input.label.clone().filter(|label| !label.is_empty()),
        cost,
        units,
    )
    .map_err(|error| ImportError::BadRequest(error.to_string()))
}

fn build_cost(journal: &Journal, input: &CostIn) -> Result<Cost, ImportError> {
    Ok(Cost {
        kind: input.kind.into(),
        amount: build_priced_amount(journal, &input.amount)?,
        inferred: false,
    })
}

/// A bare (cost-free) [`Amount`] from the wire, with its style inferred from the
/// journal. Shared by the cost annotation and the balance assertion, which are
/// the two places an amount can appear without a nested cost of its own.
fn build_priced_amount(journal: &Journal, input: &PricedAmountIn) -> Result<Amount, ImportError> {
    check_text("a commodity", &input.commodity, MAX_COMMODITY_BYTES, NONE)?;
    let commodity = Commodity(input.commodity.clone());
    let quantity = dec_from_wire(&input.quantity)?;
    let style = infer_style(journal, &commodity, quantity.places);
    Ok(Amount {
        commodity_as_written: None,
        commodity,
        quantity,
        style,
        cost: None,
        lot: None,
    })
}

/// The largest `|mantissa|` the edit wire accepts: 10^30, i.e. a 31-digit
/// significand. `Dec` math is `i128` (max ~1.7×10^38), so this leaves eight
/// decimal orders of headroom for the summing and price-scaling every report
/// does, while still being astronomically larger than any real financial amount
/// (a nonillion units, at ten decimal places). A value above this is a
/// malformed or hostile client, not a transaction someone means to record.
const MAX_WIRE_MANTISSA: i128 = 10_i128.pow(30);

/// Convert a wire decimal to a [`Dec`], rejecting values the journal must never
/// be asked to hold.
///
/// Both bounds are SEC-5. Neither the reparse-to-validate nor the round-trip
/// guard downstream catches an absurd-but-self-consistent amount: they check
/// that the value the client asked for is the value that landed, not that it was
/// a sane thing to ask for. `places` is bounded by [`MAX_PARSE_PLACES`] — the
/// precision the PARSER stores — so the wire cannot introduce an amount that
/// re-reading the journal could never reproduce. Without it,
/// `{"mantissa":"0","places":65534}` was accepted with a `201` and committed a
/// multi-hundred-byte all-zeros amount line to the user's books.
pub fn dec_from_wire(dec: &WireDecIn) -> Result<Dec, ImportError> {
    let mantissa = dec.mantissa.trim().parse::<i128>().map_err(|_| {
        ImportError::BadRequest(format!(
            "invalid amount mantissa '{}': expected a base-10 integer string",
            dec.mantissa
        ))
    })?;
    if dec.places > MAX_PARSE_PLACES {
        return Err(ImportError::BadRequest(format!(
            "amount places {} is out of range (expected 0..={MAX_PARSE_PLACES})",
            dec.places
        )));
    }
    if mantissa.unsigned_abs() > MAX_WIRE_MANTISSA.unsigned_abs() {
        return Err(ImportError::BadRequest(format!(
            "amount mantissa '{}' is out of range (expected |mantissa| <= {MAX_WIRE_MANTISSA})",
            dec.mantissa
        )));
    }
    Ok(Dec::new(mantissa, dec.places))
}

/// Infer the display style for `commodity`: its declared canonical style, else
/// the style of the first existing amount in that commodity anywhere in the
/// journal, else a sensible default. The side/spacing/decimal-mark this yields is
/// what makes the formatted amount re-parse to the same value (and pass the
/// editor's round-trip guard).
///
/// Under a `decimal-mark` directive the mark is the directive's: that is how
/// the journal reads a number written into it, whatever mark the commodity
/// shows. A commodity written only as whole numbers (`2 AAA`) shows `.`, and
/// `2.5 AAA` would read as 25 under `decimal-mark ,`.
pub fn infer_style(journal: &Journal, commodity: &Commodity, places: u32) -> AmountStyle {
    let mut style =
        find_style_for(journal, commodity).unwrap_or_else(|| default_style(commodity, places));
    if let Some(mark) = journal.decimal_mark {
        style.decimal_mark = Some(mark);
        // A group mark that is also the decimal mark could not be read back.
        if style
            .digit_groups
            .as_deref()
            .is_some_and(|groups| groups.mark == mark)
        {
            style.digit_groups = None;
        }
    }
    style
}

fn find_style_for(journal: &Journal, commodity: &Commodity) -> Option<AmountStyle> {
    // 1. The declared canonical style (a `commodity`/`D` directive).
    if let Some((_, style)) = journal
        .commodity_styles
        .iter()
        .find(|(declared, _)| declared == commodity)
    {
        return Some(style.clone());
    }
    // 2. The first amount in this commodity anywhere: posting amounts (and any
    //    nested cost amounts), balance assertions, and price directives. It
    //    stops at the first: an import asks once for every amount it writes.
    journal
        .transactions
        .iter()
        .flat_map(|txn| &txn.postings)
        // A posting an `=` rule generated is skipped: its style is borrowed
        // and its precision an exact product nobody typed.
        .filter(|posting| posting.generated.is_none())
        .flat_map(|posting| {
            let asserted = posting.balance_assertion.as_ref();
            let asserted = asserted.map(|assertion| &assertion.amount);
            posting.amounts.iter().chain(asserted)
        })
        .find_map(|amount| style_in(amount, commodity))
        .cloned()
        // Price directives come last, in the order they were declared.
        .or_else(|| {
            journal
                .prices
                .iter()
                .find(|price| price.target() == commodity)
                .map(|price| price.style().clone())
        })
}

/// The style `amount`, or the first amount nested in its cost chain, writes
/// `commodity` in.
fn style_in<'a>(amount: &'a Amount, commodity: &Commodity) -> Option<&'a AmountStyle> {
    if &amount.commodity == commodity {
        return Some(&amount.style);
    }
    let cost = amount.cost.as_ref()?;
    style_in(&cost.amount, commodity)
}

/// A default style for a commodity the journal has never seen: a symbol-only
/// commodity (e.g. `$`) renders on the left with no space; an alphabetic code
/// (e.g. `EUR`, `AAPL`) on the right, spaced. `.` decimal mark round-trips.
fn default_style(commodity: &Commodity, places: u32) -> AmountStyle {
    let symbol_only =
        !commodity.0.is_empty() && commodity.0.chars().all(|c| !c.is_ascii_alphanumeric());
    let (side, spaced) = if symbol_only {
        (CommoditySide::Left, false)
    } else {
        (CommoditySide::Right, true)
    };
    AmountStyle {
        side,
        spaced,
        decimal_mark: Some('.'),
        digit_groups: None,
        precision: places,
    }
}

// ===========================================================================
// Review rows and batch edits
// ===========================================================================

/// The most transactions one batch may edit: a card plus every similar
/// candidate ([`crate::review::SIMILAR_CAP`]), with room to spare.
pub const MAX_BATCH: usize = 1_000;

/// The longest tag name a batch may write. Tag names are words; this only
/// keeps a hostile body from writing a megabyte one.
const MAX_TAG_NAME_BYTES: usize = 256;

/// A journal row plus its review markers: what `/api/journal/rows`,
/// `/api/transactions/{index}` and every route here serve. See the module
/// docs for what `unknown` and `reviewed` mean. `reconciled` is
/// [`crate::reconcile::Reconciled::entry`].
#[derive(Serialize)]
pub struct ReviewRow<'a> {
    #[serde(flatten)]
    pub row: Row<'a>,
    pub unknown: bool,
    pub reviewed: bool,
    pub reconciled: bool,
}

impl<'a> ReviewRow<'a> {
    /// `row` (the transaction at `position`) with the markers `index` holds
    /// for it.
    pub fn at(index: &ReviewIndex, position: usize, row: Row<'a>) -> Self {
        let state = index.state_at(position);
        Self::marked(
            row,
            state,
            index.unknown_at(position),
            index.reconciled_at(position),
        )
    }

    /// `row` with the markers for a transaction in `state` that is, or is
    /// not, [`crate::review::is_unknown`] and reconciled. Public: an import's staged transactions
    /// are in no review index, so they are judged directly.
    pub fn marked(
        row: Row<'a>,
        state: Option<&ReviewState>,
        unknown: bool,
        reconciled: bool,
    ) -> Self {
        Self {
            row,
            unknown: unknown && state != Some(&ReviewState::Ignored),
            reviewed: state.is_some_and(ReviewState::is_tagged),
            reconciled,
        }
    }
}

/// One suggested category. `pub(crate)`: an import's staged
/// transactions carry the same chips.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireSuggestion {
    pub account: String,
    /// A rename reviewed transactions with this key received, or null.
    pub description: Option<String>,
    pub source: &'static str,
    /// Basis points out of 10000.
    pub confidence: u32,
    /// Strong enough for the one-keystroke chip (at least 50%).
    pub strong: bool,
    /// How many transactions back it up.
    pub count: usize,
    /// A recurring charge's usual amount and funding account, for a
    /// transaction that does not exist yet. Only
    /// `GET /api/review/suggest` fills it in, and it is left off otherwise,
    /// so a queue item's suggestions read exactly as before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recurring: Option<WireRecurringFill>,
}

/// `{amount: {commodity, quantity}, account}`: what an add form fills in
/// from a recurring charge. The amount is the edit wire's own shape, so it
/// goes straight back into a posting.
#[derive(Serialize)]
pub struct WireRecurringFill {
    pub amount: WireFillAmount,
    pub account: String,
}

#[derive(Serialize)]
pub struct WireFillAmount {
    pub commodity: String,
    pub quantity: WireDec,
}

impl From<Suggestion> for WireSuggestion {
    fn from(suggestion: Suggestion) -> Self {
        Self {
            strong: suggestion.is_strong(),
            recurring: suggestion.recurring.map(|fill| WireRecurringFill {
                amount: WireFillAmount {
                    commodity: fill.commodity.0,
                    quantity: fill.quantity.into(),
                },
                account: fill.account,
            }),
            source: match suggestion.source {
                SuggestionSource::ExactKey => "exactKey",
                SuggestionSource::RuleFile => "ruleFile",
                SuggestionSource::PayeePrefix => "payeePrefix",
                SuggestionSource::Recurring => "recurring",
            },
            account: suggestion.account,
            description: suggestion.description,
            confidence: suggestion.confidence,
            count: suggestion.count,
        }
    }
}

/// One op on the wire, tagged by `op` (camelCase). See [`EditOp`].
///
/// ```json
/// {"op": "setDescription", "description": "Blue Bottle Coffee"}
/// {"op": "setPostingAccount", "posting": 0, "account": "expenses:food:coffee"}
/// {"op": "setTxnTag", "name": "reviewed", "value": "2026-10-30"}
/// {"op": "setTxnTag", "name": "reviewed", "value": null}
/// {"op": "setTxnComment", "comment": "birthday\nsplit with Sam"}
/// {"op": "setDate", "date": "2026-10-12"}
/// {"op": "setDate2", "date2": "2026-10-14"}
/// {"op": "setDate2", "date2": null}
/// {"op": "setStatus", "status": "cleared"}
/// {"op": "setPostingStatus", "posting": 1, "status": "cleared"}
/// {"op": "setCode", "code": "1042"}
/// {"op": "setCode", "code": null}
/// {"op": "setPostingComment", "posting": 1, "comment": "gift card\nask Sam"}
/// {"op": "setPostingComment", "posting": 1, "comment": null}
/// {"op": "removePostingAssertion", "posting": 1}
/// {"op": "setPostingTag", "posting": 1, "name": "match", "value": "k7f3a2"}
/// {"op": "setPostingTag", "posting": 1, "name": "match", "value": null}
/// {"op": "addPostingTagValue", "posting": 1, "name": "nomatch", "value": "r4x9q1"}
/// {"op": "removePostingTagValue", "posting": 1, "name": "nomatch", "value": "r4x9q1"}
/// {"op": "replace", "transaction": { …the PUT /api/transactions/{index} body… }}
/// ```
///
/// A `null` (or absent) `date2`, `code` or posting `comment` removes it, and
/// a `null` (or absent) `setPostingTag` value removes every occurrence of the
/// tag on that posting. The posting-tag ops touch only the tag they
/// name, on the posting's own comment; `addPostingTagValue` and
/// `removePostingTagValue` keep a tag's other values (`nomatch:a, nomatch:b`).
/// `setPostingStatus` is what hledger counts that posting as. The mark goes on
/// the entry when its asset and liability postings all agree, else on the lines
/// that differ ([`EditOp::SetPostingStatus`]).
/// `setTxnComment` and `setPostingComment` take several lines, joined by
/// `\n`.
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum EditOpIn {
    SetDescription {
        description: String,
    },
    SetPostingAccount {
        posting: usize,
        account: String,
    },
    SetTxnTag {
        name: String,
        #[serde(default)]
        value: Option<String>,
    },
    SetTxnComment {
        comment: String,
    },
    SetDate {
        date: String,
    },
    SetDate2 {
        #[serde(default)]
        date2: Option<String>,
    },
    SetStatus {
        status: StatusIn,
    },
    SetPostingStatus {
        posting: usize,
        status: StatusIn,
    },
    SetCode {
        #[serde(default)]
        code: Option<String>,
    },
    SetPostingComment {
        posting: usize,
        #[serde(default)]
        comment: Option<String>,
    },
    RemovePostingAssertion {
        posting: usize,
    },
    SetPostingTag {
        posting: usize,
        name: String,
        #[serde(default)]
        value: Option<String>,
    },
    AddPostingTagValue {
        posting: usize,
        name: String,
        value: String,
    },
    RemovePostingTagValue {
        posting: usize,
        name: String,
        value: String,
    },
    Replace {
        transaction: AddRequest,
    },
}

/// One transaction's edits: the fingerprint it was shown with, and its ops in
/// order.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchEditIn {
    pub index: u32,
    pub fingerprint: String,
    pub ops: Vec<EditOpIn>,
}

impl BatchEditIn {
    /// The transaction this edit names.
    pub fn index(&self) -> Tindex {
        Tindex(self.index)
    }
}

/// The `409` for a transaction whose text changed since the client read it.
pub fn stale(index: u32) -> ImportError {
    ImportError::Conflict(format!(
        "transaction #{index} changed since it was loaded (another tab or an external edit); \
         nothing was saved — reload it and try again"
    ))
}

/// The ops' free text checked the way every other write path checks it: no
/// control characters that could end a journal line, and a sane length. The
/// engine refuses what hledger could not read back (a comma in a tag value);
/// this refuses what should never reach it.
fn check_ops(edit: &BatchEditIn) -> Result<(), ImportError> {
    check_op_list(&edit.ops)
}

/// `check_ops` over a bare op list — what an import's override carries:
/// the same ops, aimed at a staged transaction rather than a
/// journal one.
pub fn check_op_list(ops: &[EditOpIn]) -> Result<(), ImportError> {
    for op in ops {
        match op {
            EditOpIn::SetDescription { description } => {
                check_text("a description", description, MAX_DESCRIPTION_BYTES, TAB)?;
            }
            EditOpIn::SetPostingAccount { account, .. } => {
                check_text("an account name", account, MAX_ACCOUNT_BYTES, NONE)?;
            }
            EditOpIn::SetTxnTag { name, value } | EditOpIn::SetPostingTag { name, value, .. } => {
                check_tag(name, value.as_deref())?;
            }
            EditOpIn::AddPostingTagValue { name, value, .. }
            | EditOpIn::RemovePostingTagValue { name, value, .. } => {
                check_tag(name, Some(value))?;
            }
            EditOpIn::SetTxnComment { comment } => {
                check_text("a comment", comment, MAX_COMMENT_BYTES, COMMENT)?;
            }
            EditOpIn::SetDate { date } => check_text("a date", date, MAX_DATE_BYTES, NONE)?,
            EditOpIn::SetDate2 { date2 } => {
                if let Some(date2) = date2 {
                    check_text("a secondary date", date2, MAX_DATE_BYTES, NONE)?;
                }
            }
            EditOpIn::SetCode { code } => {
                if let Some(code) = code {
                    check_text("a code", code, MAX_CODE_BYTES, TAB)?;
                }
            }
            EditOpIn::SetPostingComment { comment, .. } => {
                if let Some(comment) = comment {
                    check_text("a comment", comment, MAX_COMMENT_BYTES, COMMENT)?;
                }
            }
            EditOpIn::SetStatus { .. }
            | EditOpIn::SetPostingStatus { .. }
            | EditOpIn::RemovePostingAssertion { .. } => {}
            EditOpIn::Replace { transaction } => refuse_generated(transaction)?,
        }
    }
    Ok(())
}

/// A tag name and value checked as [`check_op_list`] checks them.
fn check_tag(name: &str, value: Option<&str>) -> Result<(), ImportError> {
    check_text("a tag name", name, MAX_TAG_NAME_BYTES, NONE)?;
    match value {
        Some(value) => check_text("a tag value", value, MAX_COMMENT_BYTES, NONE),
        None => Ok(()),
    }
}

/// The engine's ops for one wire edit. A `replace` body is built against the
/// editor's journal, so its amounts take the journal's own styles.
pub fn engine_ops(journal: &Journal, ops: &[EditOpIn]) -> Result<Vec<EditOp>, ImportError> {
    ops.iter()
        .map(|op| {
            Ok(match op {
                EditOpIn::SetDescription { description } => {
                    EditOp::SetDescription(description.clone())
                }
                EditOpIn::SetPostingAccount { posting, account } => EditOp::SetPostingAccount {
                    posting: *posting,
                    account: account.clone(),
                },
                EditOpIn::SetTxnTag { name, value } => EditOp::SetTxnTag {
                    name: name.clone(),
                    value: value.clone(),
                },
                EditOpIn::SetTxnComment { comment } => EditOp::SetTxnComment(comment.clone()),
                EditOpIn::SetDate { date } => EditOp::SetDate(date.clone()),
                EditOpIn::SetDate2 { date2 } => EditOp::SetDate2(date2.clone()),
                EditOpIn::SetStatus { status } => EditOp::SetStatus((*status).into()),
                EditOpIn::SetPostingStatus { posting, status } => EditOp::SetPostingStatus {
                    posting: *posting,
                    status: (*status).into(),
                },
                EditOpIn::SetCode { code } => EditOp::SetCode(code.clone()),
                EditOpIn::SetPostingComment { posting, comment } => EditOp::SetPostingComment {
                    posting: *posting,
                    comment: comment.clone(),
                },
                EditOpIn::RemovePostingAssertion { posting } => {
                    EditOp::RemovePostingAssertion { posting: *posting }
                }
                EditOpIn::SetPostingTag {
                    posting,
                    name,
                    value,
                } => EditOp::SetPostingTag {
                    posting: *posting,
                    name: name.clone(),
                    value: value.clone(),
                },
                EditOpIn::AddPostingTagValue {
                    posting,
                    name,
                    value,
                } => EditOp::AddPostingTagValue {
                    posting: *posting,
                    name: name.clone(),
                    value: value.clone(),
                },
                EditOpIn::RemovePostingTagValue {
                    posting,
                    name,
                    value,
                } => EditOp::RemovePostingTagValue {
                    posting: *posting,
                    name: name.clone(),
                    value: value.clone(),
                },
                EditOpIn::Replace { transaction } => {
                    let built = Box::new(build_transaction(journal, transaction)?);
                    if transaction.lots_as_sent() {
                        EditOp::ReplaceWithLots(built)
                    } else {
                        EditOp::Replace(built)
                    }
                }
            })
        })
        .collect()
}

/// An [`EditOp`] failure as HTTP, naming the transaction it belongs to: a
/// stale fingerprint is the `409` [`stale`] words, anything else keeps its
/// usual status with `transaction #N: ` in front.
fn attributed(error: EditError, edits: &[BatchEditIn]) -> ImportError {
    match error {
        EditError::BulkTransaction { index, source } => {
            let Some(edit) = edits.get(index) else {
                return ImportError::from(*source);
            };
            match *source {
                EditError::ExternalChange => stale(edit.index),
                source => {
                    let message = format!("transaction #{}: {source}", edit.index);
                    ImportError::from(source).with_message(message)
                }
            }
        }
        other => ImportError::from(other),
    }
}

/// The checks a batch's edits pass before the editor is locked: at most
/// [`MAX_BATCH`] of them, and every op's free text sane. Shared with an
/// import's `journalEdits`, which are the same edits riding on
/// a commit; an empty list is fine there.
pub fn check_edits(edits: &[BatchEditIn]) -> Result<(), ImportError> {
    if edits.len() > MAX_BATCH {
        return Err(ImportError::BadRequest(format!(
            "a batch may edit at most {MAX_BATCH} transactions, got {}",
            edits.len()
        )));
    }
    edits.iter().try_for_each(check_ops)
}

/// `edit`'s fingerprint against the transaction's `current` one: a `404` when
/// there is no such transaction, the `409` [`stale`] words when it changed.
pub fn check_fingerprint(
    edit: &BatchEditIn,
    current: Option<&Fingerprint>,
) -> Result<(), ImportError> {
    match current {
        None => Err(ImportError::NotFound(format!(
            "no transaction with index {}",
            edit.index
        ))),
        Some(current) if current.token() != edit.fingerprint => Err(stale(edit.index)),
        Some(_) => Ok(()),
    }
}

/// Check every edit's fingerprint against `editor` and apply them all as ONE
/// [`crate::JournalEditor::apply_batch`] — in memory; the caller saves. Returns the
/// edited transactions' indices, in request order.
///
/// On any error `editor` is unchanged (`apply_batch` is atomic), so there is
/// nothing to re-sync. `pub(crate)`: an import's commit applies its
/// `journalEdits` through this, under the same lock as its own write.
pub fn apply_edits(
    editor: &mut crate::JournalEditor,
    edits: &[BatchEditIn],
) -> Result<Vec<Tindex>, ImportError> {
    let indices: Vec<Tindex> = edits.iter().map(BatchEditIn::index).collect();
    // Checked here, by token, so a stale one is named before any op is built;
    // the engine checks the same fingerprints again inside `apply_batch`.
    let current = editor.transaction_fingerprints(&indices);
    let mut batch = Vec::with_capacity(edits.len());
    for (edit, fingerprint) in edits.iter().zip(current) {
        check_fingerprint(edit, fingerprint.as_ref())?;
        let Some(fingerprint) = fingerprint else {
            continue;
        };
        batch.push((
            Tindex(edit.index),
            fingerprint,
            engine_ops(editor.journal(), &edit.ops)?,
        ));
    }
    editor
        .apply_batch(&batch)
        .map_err(|error| attributed(error, edits))?;
    Ok(indices)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_journal;

    fn written(journal: &Journal, commodity: &str, quantity: Dec) -> String {
        let commodity = Commodity(commodity.to_string());
        let style = infer_style(journal, &commodity, quantity.places);
        crate::edit::render_amount(&Amount {
            commodity_as_written: None,
            commodity,
            quantity,
            style,
            cost: None,
            lot: None,
        })
    }

    /// Under `decimal-mark ,` a commodity that shows `.` (written only as
    /// whole numbers) and one never seen are both written with `,`, so they
    /// read back as written.
    #[test]
    fn a_decimal_mark_directive_decides_the_mark_written() {
        let text = "decimal-mark ,\n\n2026-01-01\n    a  2 AAA\n    b  -2 AAA\n\n\
                    2026-01-02\n    a  1.000 CCC\n    b  -1000 CCC\n";
        let journal = parse_journal(text, "t.journal").expect("parses");
        let shown = journal.transactions[0].postings[0].amounts[0]
            .style
            .decimal_mark;
        assert_eq!(shown, Some('.'), "AAA shows a `.` mark, as hledger does");
        assert_eq!(written(&journal, "AAA", Dec::new(25, 1)), "2,5 AAA");
        assert_eq!(written(&journal, "NEW", Dec::new(25, 1)), "2,5 NEW");
        assert_eq!(written(&journal, "CCC", Dec::new(12_345, 1)), "1234,5 CCC");
        for (commodity, quantity) in [("AAA", Dec::new(25, 1)), ("CCC", Dec::new(12_345, 1))] {
            let entry = format!(
                "{text}\n2026-01-03\n    a  {}\n    b\n",
                written(&journal, commodity, quantity)
            );
            let reread = parse_journal(&entry, "t.journal").expect("parses");
            let amount = &reread.transactions[2].postings[0].amounts[0];
            assert_eq!(
                amount.quantity, quantity,
                "{commodity} reads back as written"
            );
        }
    }

    /// Without the directive, the commodity's own mark is written.
    #[test]
    fn without_the_directive_the_commodity_style_is_written() {
        let journal =
            parse_journal("2026-01-01\n    a  EUR 1.000,50\n    b\n", "t.journal").expect("parses");
        assert_eq!(written(&journal, "EUR", Dec::new(25, 1)), "EUR 2,5");
        assert_eq!(written(&journal, "NEW", Dec::new(25, 1)), "2.5 NEW");
    }
}
