//! The Ledgeline journal data model.
//!
//! These are our own plain, immutable domain types — deliberately serde-free.
//! The [`crate::wire`] layer maps them to hledger-compatible JSON; keeping the
//! model independent means the wire shape can evolve without contaminating the
//! engine's internal representation.

use crate::decimal::{Dec, DecError};
use std::path::PathBuf;
use std::sync::Arc;

/// A commodity symbol, e.g. `$`, `EUR`, `AAPL`.
///
/// `Ord`/`PartialOrd` compare by the inner symbol so a `Commodity` can key a
/// `BTreeMap` (the report engine's `MixedAmount`), giving deterministic,
/// lexically-sorted commodity iteration.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Commodity(pub String);

/// A full, colon-delimited account name, e.g. `assets:bank:checking`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AccountName(pub String);

impl AccountName {
    /// This account and all of its ancestors, most-specific first.
    ///
    /// `a:b:c` yields `["a:b:c", "a:b", "a"]`.
    #[must_use]
    pub fn self_and_ancestors(&self) -> Vec<String> {
        let segments: Vec<&str> = self.0.split(':').collect();
        (1..=segments.len())
            .rev()
            .map(|n| segments[..n].join(":"))
            .collect()
    }
}

/// A transaction's 1-based file-order index (hledger's `tindex`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Tindex(pub u32);

/// Clearing status of a transaction or posting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// No status marker.
    Unmarked,
    /// `!` pending.
    Pending,
    /// `*` cleared.
    Cleared,
}

/// Whether a posting is real, an unbalanced virtual (`(a)`), or a balanced
/// virtual (`[a]`) posting. Matches the `ptype` field of hledger's JSON output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostingType {
    /// A normal, balanced posting.
    Regular,
    /// An unbalanced virtual posting, written `(account)`; excluded from the
    /// transaction balance.
    Virtual,
    /// A balanced virtual posting, written `[account]`; balanced among the
    /// other balanced-virtual postings only.
    BalancedVirtual,
}

/// Which side of the number the commodity symbol is written on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommoditySide {
    /// Symbol on the left, e.g. `$5.00`.
    Left,
    /// Symbol on the right, e.g. `5.00 EUR`.
    Right,
}

/// Digit-group formatting: a separator and the group sizes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DigitGroups {
    /// Group separator character (e.g. `,` or `.`).
    pub mark: char,
    /// Group sizes; simple thousands grouping is `[3]`.
    pub sizes: Vec<u8>,
}

/// How an amount is rendered: side, spacing, marks, grouping, precision.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AmountStyle {
    /// Commodity side.
    pub side: CommoditySide,
    /// Whether a space separates the symbol and the number.
    pub spaced: bool,
    /// Decimal mark character, or `None` when the commodity is displayed without
    /// one (hledger's `asdecimalpoint`: `Nothing` for a commodity that only
    /// appears as integers within priced transactions).
    pub decimal_mark: Option<char>,
    /// Digit grouping, if any.
    //
    // `Arc`, not an owned `DigitGroups`: a `commodity` directive's style is
    // cloned into every amount of that commodity (`parse::parse_amount`), so
    // the group vector used to be retained once per AMOUNT while the directive
    // that declared it was charged once against the file size — a 127 KB
    // journal retained 80 MB of group entries. `parse::MAX_DIGIT_GROUPS` still
    // bounds the size of any one `DigitGroups` (the 39 entries an `i128`
    // mantissa can possibly render), but sharing the allocation via `Arc` is
    // what bounds the fan-out. `wire.rs` reads it through `Deref` and needs no
    // edit.
    pub digit_groups: Option<Arc<DigitGroups>>,
    /// Display precision (as-written fractional digit count, or the precision
    /// carried through inference).
    pub precision: u32,
}

/// Whether a cost is per-unit (`@`) or a transaction total (`@@`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostKind {
    /// Per-unit cost (`@`).
    Unit,
    /// Total cost (`@@`).
    Total,
}

/// A cost/price annotation attached to an amount.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cost {
    /// Unit vs total.
    pub kind: CostKind,
    /// The price amount itself.
    pub amount: Amount,
    /// The file writes no `@`/`@@` here: hledger inferred this cost from an
    /// entry balanced by two commodities ([`crate::implied_costs`]). Reports
    /// value through it like any other cost, while the editor and every
    /// writer leave it out and the journal view shows the amount as written.
    /// `false` for a cost read from a file or sent in a request.
    pub inferred: bool,
}

/// How a lot annotation was written, so a writer puts it back the same way
/// (`edit::render_amount`). The meaning is the same whichever spelling was used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LotNotation {
    /// hledger's own `{DATE, "LABEL", COST}` (every part optional, in that
    /// order), including the older `{{TOTAL}}` and Ledger's `{=FIXED}` braces.
    Hledger,
    /// Ledger's separate annotations after the amount, in any order:
    /// `{COST}`/`{{TOTAL}}`, `[DATE]` and `(LABEL)`.
    Ledger,
    /// A lot subaccount, `assets:broker:{2026-01-15, $50}  10 AAPL`. hledger 2
    /// reads it exactly like the annotation and reports the parent account.
    Subaccount,
}

/// The cost part of a lot annotation: `{$50}`, `{{$500}}` or `{=$50}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotCost {
    /// `{UNIT}` or `{{TOTAL}}`.
    pub kind: CostKind,
    /// Ledger's fixed-price form, `{=$50}` / `{{=$500}}`. hledger reads it as
    /// the plain form; it is kept only so a writer can repeat it.
    pub fixed: bool,
    /// The cost exactly as written: a unit cost for `{…}`, a total for `{{…}}`.
    /// Styled like any other parsed amount.
    pub amount: Amount,
    /// The per-unit cost basis hledger 2 derives from it: [`Self::amount`]
    /// itself for a unit cost, or the total divided by the annotated quantity
    /// (exact when the division terminates within ten places, else rounded to
    /// ten and displayed at eight, as hledger does). Carries the commodity's
    /// canonical style with the basis' own precision, which is what hledger
    /// reports on the derived `acost`.
    pub basis: Amount,
    /// The style hledger reports on `acostbasis.cbCost`: the literal's own
    /// (decimal mark only if written, digit groups as written), not the
    /// commodity's canonical one.
    pub basis_literal_style: AmountStyle,
}

/// A lot annotation on an amount: hledger 2's cost basis (`{2026-01-15,
/// "L1", $50}`), or Ledger's `{$50} [2026-01-15] (L1)`.
///
/// It is NOT a [`Cost`] and must never become one: `10 AAPL {$50}` acquires a
/// lot, while `10 AAPL @@ $500` is a plain conversion, and hledger 2 treats the
/// two differently. On an acquisition the annotation records the new lot; on a
/// disposal it selects existing lots (`{}` lets the reduction method choose).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lot {
    /// The lot's nominal acquisition date, ISO `YYYY-MM-DD`, when written.
    pub date: Option<String>,
    /// The lot's label (`"L1"`, or Ledger's `(L1)`), without its quotes.
    pub label: Option<String>,
    /// The cost basis, when written. `None` for `{}` and for a date- or
    /// label-only selector.
    pub cost: Option<LotCost>,
    /// Which spelling the file used.
    pub notation: LotNotation,
}

/// The display precision hledger gives a non-terminating decimal, such as a
/// unit cost divided out of a total (`defaultMaxDisplayPrecision`).
pub const REPEATING_PRECISION: u32 = 8;

/// A single-commodity amount with an optional cost and lot annotation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Amount {
    /// The commodity.
    pub commodity: Commodity,
    /// The exact quantity.
    pub quantity: Dec,
    /// Display style.
    pub style: AmountStyle,
    /// Optional transacted cost (`@`/`@@`), exactly as written.
    pub cost: Option<Box<Cost>>,
    /// Optional lot annotation (`{…}` and friends), kept apart from
    /// [`Self::cost`] — see [`Lot`].
    pub lot: Option<Box<Lot>>,
    /// The symbol and style the file wrote, when a plain commodity alias
    /// (hledger 2's `commodity USD ; alias: $`) canonicalised them: `$5` reads
    /// as `USD 5`, like hledger's JSON, and this keeps the `$`. `None` for an
    /// amount written in its canonical commodity, for one converted by a
    /// **unit** alias (`10 min` → `0.16666667 hrs`, whose quantity changed
    /// too), and for every amount not read from a file.
    ///
    /// Spelling only: nothing values, sums or compares amounts by it, and the
    /// wire never carries it. The editor writes it back for an amount an edit
    /// leaves as it was.
    pub commodity_as_written: Option<Box<WrittenCommodity>>,
}

/// How an aliased amount's commodity was written ([`Amount::commodity_as_written`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenCommodity {
    /// The alias symbol as written, unquoted.
    pub symbol: Commodity,
    /// The amount's style as written, before the canonical commodity's style
    /// replaced it.
    pub style: AmountStyle,
}

impl Amount {
    /// What this amount is worth **at cost** — hledger's `-B`/`--cost`: the cost
    /// commodity and the quantity its annotation names, or the amount itself
    /// when it carries none.
    ///
    /// This is the single definition of "at cost" in the engine. The parser
    /// infers elided amounts and verifies transaction balance through it
    /// (`parse::cost_value`), and the grouped balance sheet totals accounts
    /// through it, so that report's check line is *exactly* the residual the
    /// parser would call an imbalance. The two cannot drift into disagreeing
    /// about whether a journal balances.
    ///
    /// A `@@` TOTAL cost is the written total, negated on a negative amount
    /// (hledger's `costp`): `-3 AAPL @@ $600.00` costs `$-600.00`, and
    /// `-1 AAPL @@ $-90` costs `$90` (checked on hledger 2.0.99,
    /// 2026-12-21).
    ///
    /// With no `@`/`@@`, a lot annotation's cost stands in for it, as hledger 2
    /// does: `10 AAPL {$50}` is worth `$500`. A written `@` always wins: this
    /// is the value a posting BALANCES at. A report valuing at cost wants
    /// [`Self::at_cost_basis`].
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow.
    pub fn at_cost(&self) -> Result<(&Commodity, Dec), DecError> {
        if let Some(cost) = self.cost.as_deref() {
            let quantity = match cost.kind {
                CostKind::Unit => self.quantity.mul(cost.amount.quantity)?,
                CostKind::Total => self.signed_total(cost.amount.quantity)?,
            };
            return Ok((&cost.amount.commodity, quantity));
        }
        match self.lot_cost() {
            Some(lot) => Ok((&lot.basis.commodity, self.lot_basis_value(lot)?)),
            None => Ok((&self.commodity, self.quantity)),
        }
    }

    /// What this amount is worth at cost in a REPORT — hledger 2's
    /// `-B`/`--value=cost` (`amountCostBasis`): its lot basis when it has one,
    /// else its transacted cost, else itself. A disposal (`-5 AAPL {$50} @
    /// $70`) counts at what the units cost, `$-250`; lot tracking's gain
    /// posting carries the `$-100` difference from the proceeds, so a balance
    /// sheet at cost still balances ([`crate::lots`]). On an acquisition the
    /// two agree.
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow.
    pub fn at_cost_basis(&self) -> Result<(&Commodity, Dec), DecError> {
        match self.lot_cost() {
            Some(lot) => Ok((&lot.basis.commodity, self.lot_basis_value(lot)?)),
            None => self.at_cost(),
        }
    }

    /// The display precision of `product`, this price times a quantity, as
    /// hledger shows a posting valued at its cost (`amountCost`, then
    /// `amountSetFullPrecisionUpTo`): every digit the product has, and never
    /// fewer than the price's own precision. A price that is a non-terminating
    /// decimal (it holds more places than it shows, like `$500 / 3`) makes
    /// the product non-terminating too, shown at [`REPEATING_PRECISION`].
    ///
    /// Checked on hledger 2.0.99, 2026-12-21: `0.5 X @ $1.255` gives
    /// `$-0.6275`, `2 X @ $1.5` gives `$-3.0`, `3 X {{$500}}` gives
    /// `$-500.00000000`.
    #[must_use]
    pub fn product_precision(&self, product: Dec) -> u32 {
        if self.quantity.normalized().places > self.style.precision {
            REPEATING_PRECISION
        } else {
            self.style.precision.max(product.normalized().places)
        }
    }

    /// Whether the amount carries a cost OR a lot annotation — what a code path
    /// that only handles plain amounts must refuse (it used to ask only
    /// `cost.is_some()`, back when `{$50}` was read as a cost).
    #[must_use]
    pub fn is_annotated(&self) -> bool {
        self.cost.is_some() || self.lot.is_some()
    }

    /// The lot annotation's cost, when it has one.
    #[must_use]
    pub fn lot_cost(&self) -> Option<&LotCost> {
        self.lot.as_deref().and_then(|lot| lot.cost.as_ref())
    }

    /// What this amount's units cost at their lot basis: the quantity times
    /// the per-unit basis. For a `{{TOTAL}}` whose division by the quantity
    /// does not terminate, the total itself at the basis' ten places — what
    /// hledger 2 reports, since it multiplies back an unrounded basis.
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow.
    pub fn lot_basis_value(&self, lot: &LotCost) -> Result<Dec, DecError> {
        let product = self.quantity.mul(lot.basis.quantity)?;
        match lot.kind {
            CostKind::Unit => Ok(product),
            CostKind::Total => {
                let total = self.signed_magnitude(lot.amount.quantity)?;
                if product == total {
                    Ok(product)
                } else {
                    total.rounded(lot.basis.quantity.places)
                }
            }
        }
    }

    /// A written `@@` total as hledger holds it: negated when this amount is
    /// negative.
    pub(crate) fn signed_total(&self, written: Dec) -> Result<Dec, DecError> {
        if self.quantity.mantissa < 0 {
            written.neg()
        } else {
            Ok(written)
        }
    }

    /// `cost`, one of this amount's, as hledger's JSON gives its quantity: a
    /// `@@` total [as hledger holds it](Self::signed_total), a unit cost as
    /// written.
    pub(crate) fn json_cost_quantity(&self, cost: &Cost) -> Dec {
        let written = cost.amount.quantity;
        match cost.kind {
            CostKind::Unit => written,
            CostKind::Total => self.signed_total(written).unwrap_or(written),
        }
    }

    /// `magnitude`'s absolute value with this amount's sign (a lot's
    /// `{{TOTAL}}` is a magnitude).
    fn signed_magnitude(&self, magnitude: Dec) -> Result<Dec, DecError> {
        let magnitude = magnitude.abs()?;
        if self.quantity.mantissa < 0 {
            magnitude.neg()
        } else {
            Ok(magnitude)
        }
    }

    /// The transacted cost hledger 2 reports for this amount (`acost`): the
    /// written `@`/`@@`, or, with neither, a per-unit cost derived from the
    /// lot annotation's basis. `None` when there is neither.
    ///
    /// The derived cost exists for reporting only. It is never written back as
    /// `@` (that would turn a lot into a conversion).
    #[must_use]
    pub fn effective_cost(&self) -> Option<CostView<'_>> {
        if let Some(cost) = self.cost.as_deref() {
            return Some(CostView {
                kind: cost.kind,
                amount: &cost.amount,
                inferred: cost.inferred,
            });
        }
        self.lot_cost().map(|lot| CostView {
            kind: CostKind::Unit,
            amount: &lot.basis,
            inferred: false,
        })
    }

    /// The cost the journal view shows: [`Self::effective_cost`], without a
    /// cost inferred from the entry's amounts ([`Cost::inferred`]), which the
    /// file does not write and `hledger print` does not show.
    #[must_use]
    pub fn shown_cost(&self) -> Option<CostView<'_>> {
        match self.cost.as_deref() {
            Some(cost) if cost.inferred => self.lot_cost().map(|lot| CostView {
                kind: CostKind::Unit,
                amount: &lot.basis,
                inferred: false,
            }),
            _ => self.effective_cost(),
        }
    }

    /// The written `@`/`@@`: [`Self::cost`] unless it was inferred
    /// ([`Cost::inferred`]). What a writer puts in a file.
    #[must_use]
    pub fn written_cost(&self) -> Option<&Cost> {
        self.cost.as_deref().filter(|cost| !cost.inferred)
    }
}

/// A borrowed view of a cost: a written [`Cost`], or the per-unit cost a lot
/// basis stands for ([`Amount::effective_cost`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CostView<'a> {
    /// Unit vs total.
    pub kind: CostKind,
    /// The price amount.
    pub amount: &'a Amount,
    /// Inferred from the entry's amounts ([`Cost::inferred`]).
    pub inferred: bool,
}

impl CostView<'_> {
    /// An owned [`Cost`] with the same kind and amount.
    #[must_use]
    pub fn to_cost(self) -> Cost {
        Cost {
            kind: self.kind,
            amount: self.amount.clone(),
            inferred: self.inferred,
        }
    }
}

/// A 1-based source location.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourcePos {
    /// 1-based line.
    pub line: u32,
    /// 1-based column.
    pub column: u32,
}

/// A `= AMOUNT` balance assertion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BalanceAssertion {
    /// The asserted amount.
    pub amount: Amount,
    /// Subaccount-inclusive assertion, written with a trailing `*` (`=*`/`==*`):
    /// the asserted balance includes the account's subaccounts.
    pub inclusive: bool,
    /// Total assertion, written `==`/`==*`: asserts the account holds *only* the
    /// asserted commodity, i.e. every other commodity's balance is zero.
    pub total: bool,
    /// Position of the `=` sign.
    pub position: SourcePos,
}

/// A posting within a transaction. After balancing, `amounts` is fully
/// populated (an inferred posting may carry one amount per unbalanced
/// commodity — a mixed amount).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Posting {
    /// Posting-level status.
    pub status: Status,
    /// Real / virtual / balanced-virtual (hledger's `ptype`).
    pub ptype: PostingType,
    /// The posting's account: the name as written, after the account aliases
    /// in force and then the `apply account` parent (hledger 2's order), as
    /// hledger reports it.
    pub account: AccountName,
    /// The account exactly as the posting line writes it — before aliases and
    /// the `apply account` parent, without status mark, brackets or lot
    /// subaccount — when that differs from [`Self::account`]. `None` when the
    /// line writes the final name itself, and for every posting not read from
    /// a file (a request body, an importer's draft, a generated posting).
    ///
    /// Spelling only, never a second identity: reports, queries and the wire
    /// all use [`Self::account`]. The editor writes it back for a posting an
    /// edit leaves on the same account, so `checking` stays `checking` under
    /// `alias checking = assets:bank:checking`.
    pub account_as_written: Option<String>,
    /// The posting's amounts (a mixed amount; length 1 for explicit postings).
    pub amounts: Vec<Amount>,
    /// Optional balance assertion.
    pub balance_assertion: Option<BalanceAssertion>,
    /// Posting date (hledger's `pdate`), set from a `date:` comment tag and
    /// normalized to ISO `YYYY-MM-DD` (yearless values take the transaction's
    /// year). `None` when the posting has no `date:` tag.
    pub date: Option<String>,
    /// Secondary posting date (`pdate2`), from a `date2:` tag.
    pub date2: Option<String>,
    /// Raw comment text, including a trailing newline, or empty.
    pub comment: String,
    /// The posting's **own** comment tags (not account-inherited ones).
    pub tags: Vec<(String, String)>,
    /// `Some` when an `= QUERY` auto-posting rule generated this posting
    /// ([`crate::auto::apply`]); `None` for every posting written in a file.
    ///
    /// The ONE marker the edit path keys off: a generated
    /// posting is never written back, never counted in a position the editor
    /// maps to a line, and never read for display-style inference. hledger's
    /// `generated-posting` tag rides along in [`Self::tags`] for parity, but
    /// tag text is a user-writable comment and is never trusted for this.
    /// Behind an [`Arc`] so a cloned posting costs one pointer, not a copy.
    pub generated: Option<Arc<Generated>>,
    /// The file writes this posting WITHOUT an amount: what
    /// [`Self::amounts`] holds was inferred by the parser's balancer (or, for a
    /// `(virtual)` leg, is empty). A posting whose only content after the
    /// account is a balance assertion (`assets:cash  = $99.00`) counts too —
    /// hledger reads no amount there either.
    ///
    /// The wire carries it so an editor can leave the leg blank, and a save
    /// that re-renders the transaction keeps it auto-balancing instead of
    /// freezing the inferred value into the file. `false` for every posting
    /// that is not read from a file (a request body says it directly, with an
    /// empty `amounts`).
    ///
    /// An elided posting that carries a balance assertion is a BALANCE
    /// ASSIGNMENT ([`Self::is_balance_assignment`]): hledger computes its
    /// amount from the account's running balance, not by balancing the
    /// transaction ([`crate::assignments`]).
    pub elided: bool,
    /// How hledger 2's lot tracking read this posting ([`crate::lots`]):
    /// `None` for a posting that moves no lot, and for every posting of a
    /// journal lot tracking has not run over (the editor's model, a
    /// request body). Behind an [`Arc`] so a cloned posting costs a pointer.
    pub lot: Option<Arc<PostingLot>>,
    /// hledger's hidden tags for a posting's part in a lot entry that
    /// [`Self::lot`] does not carry: equity conversion postings and the
    /// postings they stand for, and in-kind disposals priced at cost.
    /// Empty everywhere lot tracking has not run.
    pub lot_marks: LotMarks,
}

/// hledger's hidden posting tags `_cost-posting`, `_conversion-posting`,
/// `_atcost-disposal`, and in a report's journal with `--lots`,
/// `_lotsplit-posting` and `_lot-parent-assertion` ([`Posting::lot_marks`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LotMarks {
    /// `_cost-posting`: equity conversion postings represent this posting's
    /// cost, so balancing ignores the cost (hledger's
    /// `postingCostIsRedundant`).
    pub cost_posting: bool,
    /// `_conversion-posting`: one of a matched pair of equity conversion
    /// postings.
    pub conversion_posting: bool,
    /// `_atcost-disposal`: units disposed of without a price, received by a
    /// non-lot account, and so priced at their cost basis.
    pub atcost_disposal: bool,
    /// `_lotsplit-posting`: one lot's part of a posting lot tracking split
    /// across several lots, shown on its own with `--lots`.
    pub lot_split: bool,
    /// `_lot-parent-assertion`: the zero posting to the parent account that
    /// carries a balance assertion lot tracking moved off a lot posting,
    /// shown with `--lots`.
    pub parent_assertion: bool,
}

impl Posting {
    /// A balance ASSIGNMENT: no amount written, only a balance assertion
    /// (`liabilities:card  = $0`). hledger sets such a posting's amount to
    /// whatever brings the account's running balance to the asserted one, so
    /// its amount depends on every posting before it — see
    /// [`crate::assignments`], which computes it.
    #[must_use]
    pub fn is_balance_assignment(&self) -> bool {
        self.elided && self.balance_assertion.is_some()
    }

    /// The amounts to value this posting AT COST by ([`Amount::at_cost_basis`]):
    /// its lot fragments when lot tracking split it across lots (a multi-lot
    /// disposal's single amount carries only the basis fields its lots agree
    /// on, often none), else its own amounts. hledger converts the fragments
    /// to cost before collapsing them, for the same reason.
    pub fn amounts_at_cost(&self) -> impl Iterator<Item = &Amount> {
        let fragments = self
            .lot
            .as_deref()
            .filter(|lot| lot.fragments.len() > 1)
            .map(|lot| lot.fragments.iter().map(|fragment| &fragment.amount));
        let own = fragments.is_none().then(|| self.amounts.iter());
        fragments
            .into_iter()
            .flatten()
            .chain(own.into_iter().flatten())
    }
}

/// What produced a posting the file does not write ([`Posting::generated`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Generated {
    /// An `= QUERY` auto-posting rule ([`crate::auto::apply`]).
    Rule(RuleRef),
    /// hledger 2's lot tracking ([`crate::lots`]): an inferred realised-gain
    /// posting, or the fee part it split off a lot transfer. hledger tags
    /// both `generated-posting`, and re-infers them on every read, so they
    /// are never written into a file.
    Lots,
    /// An equity conversion posting `--infer-equity` added for a cost; only
    /// in the journal of a report given the flag.
    Conversion,
}

impl Generated {
    /// The `=` rule, when a rule generated the posting.
    #[must_use]
    pub fn rule(&self) -> Option<&RuleRef> {
        match self {
            Self::Rule(rule) => Some(rule),
            Self::Lots | Self::Conversion => None,
        }
    }
}

/// How hledger 2's lot tracking classified a posting (its hidden `_ptype`
/// tag).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LotRole {
    /// A new lot: a lot inflow (positive in an asset account, negative in a
    /// liability account holding a short position).
    Acquire,
    /// Lots sold, given away or covered: a lot outflow.
    Dispose,
    /// The sending side of a lot transfer.
    TransferFrom,
    /// The receiving side of a lot transfer, which recreates the lots.
    TransferTo,
    /// A realised-gain posting, written or inferred.
    Gain,
}

impl LotRole {
    /// hledger's `ptype` tag value.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Acquire => "acquire",
            Self::Dispose => "dispose",
            Self::TransferFrom => "transfer-from",
            Self::TransferTo => "transfer-to",
            Self::Gain => "gain",
        }
    }
}

/// What lot tracking made of one posting ([`Posting::lot`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostingLot {
    /// How the posting was classified.
    pub role: LotRole,
    /// One entry per lot the posting acquired, disposed of or moved, as
    /// `hledger print --lots -x` shows it; empty for a gain posting.
    pub fragments: Vec<LotFragment>,
    /// The amounts the file writes on this posting, exactly as parsed: what
    /// an editor shows and sends back. Lot tracking changes the served
    /// amounts (an inferred basis or `@`, a transfer's fee split off), so
    /// they are not what to write. Empty for an amountless posting and for
    /// one lot tracking generated.
    pub written: Vec<Amount>,
}

/// One lot's part in a posting ([`PostingLot::fragments`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotFragment {
    /// The lot subaccount hledger keeps the lot in, `assets:broker:{2026-01-15,
    /// $50}` (without the cost under an AVERAGE method, whose pooled cost
    /// changes).
    pub account: String,
    /// The quantity this lot moved, signed as posted, with the lot's full cost
    /// basis (date, label and per-unit cost) and the transacted cost, if any.
    pub amount: Amount,
}

/// Which `= QUERY` rule generated a posting ([`Generated::Rule`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleRef {
    /// The rule's position in the rule list it was applied from — for the
    /// main journal, [`Journal::auto_rules`]; for a projection scenario, its
    /// own rules. Stable for one parse of the journal.
    pub rule: usize,
    /// The file the rule was read from, as [`AutoPostingRule::source_file`].
    pub source_file: PathBuf,
    /// The rule's `=` line, 1-based, in [`Self::source_file`].
    pub line: u32,
    /// The rule's query as written (`revenue:sales tag:_generated-transaction`).
    pub query: String,
}

/// A journal transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transaction {
    /// 1-based file order.
    pub index: Tindex,
    /// Primary date, `YYYY-MM-DD`.
    pub date: String,
    /// Secondary date, if any.
    pub date2: Option<String>,
    /// Transaction status.
    pub status: Status,
    /// Optional `(code)`.
    pub code: String,
    /// The full description string (never split on `|`).
    pub description: String,
    /// Raw transaction comment (trailing newline) or empty.
    pub comment: String,
    /// The comment lines directly above the transaction, with no blank line
    /// between (hledger 2's `tprecedingcomment`): each line exactly
    /// as written — indentation, `;`/`#`/`*` marker and trailing spaces
    /// included — and each ending in `\n`. Empty when there are none.
    // The editor's delete, date-ordered insert and the date sort carry these
    // lines with the transaction (`edit::carried_comment_start`).
    pub preceding_comment: String,
    /// Transaction tags parsed from its comment.
    pub tags: Vec<(String, String)>,
    /// The postings, in file order.
    pub postings: Vec<Posting>,
    /// The `apply account` parent in force where the transaction is written
    /// (`a:b` inside nested blocks), which the parser put in front of every
    /// account its lines write. `None` outside such a block, and for a
    /// transaction not read from a file. The editor writes accounts without it
    /// ([`Posting::account_as_written`]).
    pub account_prefix: Option<String>,
    /// `[first line, line after last posting]`, both at column 1. The lines are
    /// relative to [`source_file`](Self::source_file), NOT to the main journal.
    pub source_span: (SourcePos, SourcePos),
    /// The resolved (absolute, canonicalized when it exists on disk) path of the
    /// file this transaction was parsed from — the same file its `source_span`
    /// lines are relative to. For a transaction in an `include`d file this is the
    /// included file, not the main journal. The editor locates the transaction by
    /// it, and the wire reports it as `tsourcepos`/`baposition`'s `sourceName`
    /// whenever it is not the main file (as hledger does).
    pub source_file: PathBuf,
}

/// An `account NAME  ; tags...` declaration, with the indented `;` lines
/// directly under it, which hledger reads as the rest of its comment (see
/// `parse::directives::account_comment_line` for the verified rules).
///
/// [`Journal::accounts`] holds ONE of these per account. An account declared
/// more than once (in two included files, or twice in one file) is legal in
/// hledger and merged the way hledger merges it: this entry is the FIRST
/// directive (its position, file, comment and subdirectives; hledger takes the
/// declaration order and `--positions` from it too), [`Self::tags`] are every
/// directive's tags, and each later directive is kept, exactly as written, in
/// [`Self::repeats`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountDeclaration {
    /// The declared account.
    pub name: AccountName,
    /// Tags parsed from the declaration comment — the directive's own line,
    /// then each comment line under it — in file order, a repeated tag every
    /// time it is written; then one `alias` tag per `alias NAME` subdirective.
    ///
    /// For an account declared more than once: every directive's tags, in
    /// declaration order (hledger 2 accumulates them), except that the
    /// `type:` tag hledger takes is moved to the front of the `type:` tags,
    /// so every reader that takes the first one agrees with hledger (see
    /// `parse::settle_repeated_type`).
    pub tags: Vec<(String, String)>,
    /// Raw declaration comment, including a trailing newline, or empty. Mirrors
    /// hledger's `adicomment` (e.g. `"type: C\n"`): one line per comment line,
    /// the first the directive's own (empty when it has none, so
    /// `"\nbudget: monthly\n"` when only an indented line has one).
    pub comment: String,
    /// How many indented `;` lines directly under the directive continue its
    /// comment (they are lines `position.line + 1 ..= position.line +
    /// comment_lines`).
    pub comment_lines: u32,
    /// The rest of the directive's indented block after those comment lines,
    /// each trimmed, in file order: hledger reads them as subdirectives and
    /// applies only `alias NAME` (also in [`Self::aliases`]); a `note`, a `#`
    /// comment, or a `;` line after any of them is read and ignored.
    pub subdirectives: Vec<String>,
    /// Position of the `account` keyword (column is always 1 for a top-level
    /// directive). Matches the `adisourcepos` field of hledger's JSON output.
    pub position: SourcePos,
    /// The resolved file this was declared in, like [`Transaction::source_file`].
    pub source_file: PathBuf,
    /// Alternate names hledger 2 rewrites to this account: every `alias:` tag
    /// value, then every indented `alias NAME` subdirective, in file order.
    /// Applied from the directive on, like an `alias NAME = ACCOUNT` directive
    /// (`crate::parse`); a subdirective also reads as an `alias:` tag.
    /// Every directive's, for an account declared more than once.
    pub aliases: Vec<String>,
    /// Every later `account` directive for the same account, in declaration
    /// order, each exactly as written (its own tags, comment, position and
    /// file; its own `repeats` empty). Empty for an account declared once,
    /// which is the norm: a repeat is legal but worth a warning
    /// (`duplicate-account-declaration`), and an editor that rewrites every
    /// line naming the account (a rename) must visit these too
    /// ([`Self::directives`]).
    pub repeats: Vec<AccountDeclaration>,
}

impl AccountDeclaration {
    /// Every `account` directive behind this entry, first to last: this one,
    /// then its [`Self::repeats`]. Only position, file, comment and
    /// subdirectives are per directive; the first item's tags are the merged
    /// ones.
    pub fn directives(&self) -> impl Iterator<Item = &AccountDeclaration> {
        std::iter::once(self).chain(&self.repeats)
    }
}

/// An `alias:` tag on a `commodity` directive (hledger 2): another symbol for
/// the declared commodity, optionally a differently sized unit of it
/// (`alias: 60 min` on `commodity 1.00 hrs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommodityAlias {
    /// The declared (canonical) commodity.
    pub commodity: Commodity,
    /// The alias symbol, unquoted.
    pub symbol: String,
    /// How many alias units make one canonical unit, when the tag gives a
    /// quantity (`60` in `alias: 60 min`).
    pub quantity: Option<Dec>,
}

/// Whether an `assert` rule requires matching rows to be absent or present.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssertMode {
    /// `assert none …`: no report row may match.
    None,
    /// `assert some …`: at least one must.
    Some,
}

/// A `skip DATE_OR_PERIOD  ; why` line under an `assert` rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssertSkip {
    /// The date or period expression, as written.
    pub period: String,
    /// The comment, trimmed, or empty.
    pub comment: String,
}

/// hledger 2's `assert (none|some)[ PERIODEXPR][  QUERY]` directive: a journal
/// rule hledger checks every time it reads the journal.
///
/// Parsed and stored only. Evaluating it is a diagnostic, not a parse error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssertRule {
    /// `none` or `some`.
    pub mode: AssertMode,
    /// The checkpoints, when a period expression is written (`daily`,
    /// `monthly to this month`).
    pub period: Option<PeriodSpec>,
    /// The query, as written (quotes and all); empty when there is none.
    pub query: String,
    /// The same-line comment, trimmed, or empty.
    pub comment: String,
    /// Indented `skip` lines, in file order.
    pub skips: Vec<AssertSkip>,
    /// Position of the `assert` keyword.
    pub position: SourcePos,
    /// The resolved file it was read from.
    pub source_file: PathBuf,
}

/// Something the parser read but hledger 2 would treat differently, or a
/// Ledgeline-only tag it ignores: a diagnostic, never a refusal to open the
/// journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseFinding {
    /// What kind of problem.
    pub kind: FindingKind,
    /// The file the line is in.
    pub source_file: PathBuf,
    /// The 1-based line.
    pub line: u32,
    /// The 0-based index into [`Journal::transactions`] when the line is part
    /// of a transaction.
    pub transaction: Option<usize>,
    /// The account directive's name, when the finding is about one.
    pub account: Option<String>,
    /// Human-readable, hledger-style.
    pub message: String,
}

/// The kinds of [`ParseFinding`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindingKind {
    /// Syntax hledger 1.x accepted and hledger 2 rejects: a decimal mark that
    /// contradicts the `decimal-mark` directive, `1.2.34` under `decimal-mark
    /// .`, an empty account name part, an unquoted `(` commodity, an `end
    /// apply` with nothing open. Ledgeline reads it the hledger 1 way. Also
    /// a `commodity` or `D` format with no decimal mark, which hledger 1.x
    /// refused too, and which Ledgeline reads as written.
    Strict,
    /// An `include` of CSV data or a rules file that can't be converted, for
    /// a reason hledger 2 refuses the journal over too: no rules file, a rule
    /// or a row that can't be read, no such file. Ledgeline reads the rest of
    /// the journal without its transactions.
    CsvInclude,
    /// An `include` of CSV data that hledger 2 may read and Ledgeline won't
    /// or can't: rules that run a command (`source … |`), a file the vault
    /// refuses to open, a construct the rules engine doesn't run. Its
    /// transactions are missing here, so nothing worked out from this journal
    /// is hledger's answer.
    CsvUnread,
    /// Something a wildcard `include` matches in hledger 2 that Ledgeline
    /// won't or can't read: a link into a hidden or system location, a hidden
    /// folder, a name it can't hold. As for [`Self::CsvUnread`], what it holds
    /// is missing here, and may be rules that run a command.
    IncludeSkipped,
    /// A lot-tracking error hledger 2 refuses the journal for (no lots to
    /// sell, an ambiguous selector, a wrong gain amount, …). Ledgeline reads
    /// the entry without its lot processing and says why ([`crate::lots`]).
    Lots,
    /// Under `--auto`, a transaction matched by an `=` rule holding a balance
    /// assignment, which hledger refuses the journal for. Ledgeline doesn't
    /// apply the rule ([`crate::auto::apply_journal`]). `line` is the rule's.
    AutoRule,
    /// A `commodity` directive tag Ledgeline reads and hledger ignores, with
    /// a value Ledgeline can't use: a `currency:` that isn't a currency code,
    /// or one contradicting an earlier directive's
    /// ([`crate::holdings::commodities`]). Ignored; the journal reads on.
    CommodityTag,
}

/// An `alias OLD = NEW` / `alias /REGEX/ = REPLACEMENT` directive.
///
/// Recorded like [`AccountDeclaration`], and applied to the account names read
/// while it is in force, as hledger 2 applies it (see
/// `crate::parse`). See [`crate::aliases`] for the format-preserving editor
/// over these lines.
///
/// The one thing this type is *for* is the import pipeline: hledger's `alias`
/// directive does not reach a CSV during `hledger import` (verified against
/// 1.52 — the account came through unmapped), but `--alias` does, so the server
/// forwards these on every invocation that reads a statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasDirective {
    /// The left-hand side, whitespace-trimmed. For [`regex`](Self::regex) this is
    /// the pattern **without** its surrounding slashes.
    pub pattern: String,
    /// The right-hand side, whitespace-trimmed and otherwise verbatim to end of
    /// line.
    ///
    /// There is deliberately no comment stripping. `alias a = b ; note` declares
    /// the account literally named `b ; note` — verified against hledger 1.52 —
    /// so treating the `;` as a comment would record a mapping the file does not
    /// contain.
    pub replacement: String,
    /// Whether the left-hand side was written `/REGEX/`.
    pub regex: bool,
    /// The resolved file this was declared in, like [`Transaction::source_file`].
    pub source_file: PathBuf,
    /// Position of the `alias` keyword (column is always 1: a directive is
    /// top-level).
    pub position: SourcePos,
    /// A later `end aliases` **in the same file** closed this alias's scope.
    ///
    /// hledger's aliases are positional and file-scoped: they apply from their
    /// line to the end of their file (flowing into anything `include`d after
    /// them, never back out), and `end aliases` stops them early. An ended alias
    /// is still parsed, listed and editable — it is simply never forwarded to
    /// `--alias`, because `--alias` is global and the user wrote down where this
    /// one stops. See [`Journal::aliases_in_force`].
    pub ended: bool,
}

/// One of hledger's five fixed intervals — the *unit* a period expression
/// counts in, and the same five a report buckets by.
///
/// This type deliberately does NOT describe a whole period expression. It is one
/// word (`weekly`, or the `weeks` in `every 2 weeks`); the multiplier, the
/// anchor and the bounds live in [`PeriodSpec`]. Keeping it a payload-free
/// five-variant enum is what lets it go on meaning "a report interval" to
/// [`crate::reports`] and "a recurrence the editor can write" to
/// [`crate::periodic`], which are the only two questions anything asks of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeriodExpr {
    /// `daily`.
    Daily,
    /// `weekly` (ISO weeks, Mon–Sun).
    Weekly,
    /// `monthly`.
    Monthly,
    /// `quarterly`.
    Quarterly,
    /// `yearly`.
    Yearly,
}

/// Where inside its unit an anchored rule fires.
///
/// Weekdays are ISO numbers — 1 = Monday … 7 = Sunday — matching
/// `reports::periods`' own weekday convention, so an anchor never has to be
/// translated between two numberings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    /// `every 15th day of month`: the Nth day of each month, clamped to the
    /// month's length (hledger's `every 31st day of month` fires on Feb 28).
    DayOfMonth(u32),
    /// `every 3rd tuesday of month`: the Nth `weekday` of each month.
    NthWeekday {
        /// 1-based ordinal within the month.
        nth: u32,
        /// ISO weekday, 1 = Monday.
        weekday: u32,
    },
    /// `every tuesday` / `every 2nd day of week`: one weekday each week.
    Weekday(u32),
    /// `every weekday`, `every weekendday`, `every mon,wed,fri`: several
    /// weekdays each week. A bit per ISO weekday, bit 0 = Monday; never zero.
    Weekdays(u8),
}

/// The shape of a period expression, once its words are understood.
///
/// The variants are the ones hledger's grammar actually produces, not a
/// convenient subset: a journal that hledger opens must open here too, and a
/// form we cannot compute is [`PeriodKind::Unsupported`] — still parsed, still
/// carried, still locked — rather than a refused journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeriodKind {
    /// `daily` … `yearly`, `every month`, `biweekly`, `every 2 weeks`: a fixed
    /// unit with a multiplier (1 unless written otherwise).
    Every {
        /// The unit counted.
        unit: PeriodExpr,
        /// How many units per step; 1 for a bare interval.
        multiplier: u32,
    },
    /// `every 15th day of month`, `every 3rd tuesday of month`, `every tuesday`:
    /// one occurrence per `unit`, on a day the anchor names rather than on the
    /// unit's first day.
    Anchored {
        /// The unit counted — `Monthly` or `Weekly`.
        unit: PeriodExpr,
        /// Which day within it.
        anchor: Anchor,
    },
    /// `every 12/25` — one occurrence a year on a fixed month/day.
    Annual {
        /// 1-12.
        month: u32,
        /// 1-31, clamped to the month's length.
        day: u32,
    },
    /// `~ 2027-03-01`, `~ 2027-03`, `~ from D to D2`: fires exactly once.
    Once,
    /// Syntactically well-formed to hledger (or not), but not a recurrence this
    /// engine can enumerate — `every weekday`, `every weekendday`, anything the
    /// grammar below does not recognise. Kept whole, via [`PeriodSpec::raw`].
    ///
    /// This is the variant that replaces a failed parse: a period
    /// expression is one line of one
    /// rule, and refusing to open a 40,000-line ledger over it is not a
    /// proportionate response.
    Unsupported,
}

/// One of hledger's period-expression shapes, as written.
///
/// `raw` is the bytes between `~` and the double space, preserved so the editor
/// can quote a rule it will not rewrite and so a rewrite that does not touch the
/// header is provably byte-identical.
///
/// # The two bounds are not symmetric
///
/// Verified against hledger 1.52 (`bal -M --budget` over scratch journals):
///
/// - `from D` is the **phase anchor**, used raw. `~ monthly from 2026-01-15`
///   fires on the 15th of each month, not on the 1st; `~ monthly from 2026-01-31`
///   fires Jan 31, Feb 28, Mar 31 — i.e. `anchor + i months` with the day clamped
///   per target month, NOT an iterated add (which would stick at Feb 28).
/// - `to D` is an **exclusive filter** on the occurrence date, with no snapping.
///   `~ monthly from 2026 to 2028` yields exactly 24 occurrences, 2026-01 through
///   2027-12.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriodSpec {
    /// The period expression exactly as the file writes it, between `~` and the
    /// two-space gap, trimmed.
    pub raw: String,
    /// What the expression says, once understood.
    pub kind: PeriodKind,
    /// The `from` date, normalized to ISO `YYYY-MM-DD` (`from 2027` is
    /// `2027-01-01`). The rule's phase anchor; see the type docs.
    pub start: Option<String>,
    /// The `to` date, normalized to ISO `YYYY-MM-DD`. **EXCLUSIVE**, as hledger
    /// writes it — an occurrence exactly on this date does not fire.
    pub end: Option<String>,
}

impl PeriodSpec {
    /// The fixed interval this rule steps by, or `None` when it is not a **bare**
    /// one.
    ///
    /// "Bare" means all three things at once: one of the five units, no
    /// multiplier, and no `from`/`to`. Anything else — `every 2 weeks`,
    /// `every 15th day of month`, `monthly from 2027` — answers `None`, because
    /// the single word this returns cannot express what it leaves out, and a
    /// caller that wrote the word back into a journal would silently drop the
    /// rest of the rule.
    ///
    /// This is the editor's question and the lock's question. It is deliberately
    /// **not** the goal-generation question: `reports::budget::occurrences` reads
    /// the whole spec, because `~ monthly from 2027 to 2028` does contribute
    /// goals and hledger says which ones.
    #[must_use]
    pub fn interval(&self) -> Option<PeriodExpr> {
        match self.kind {
            PeriodKind::Every {
                unit,
                multiplier: 1,
            } if self.start.is_none() && self.end.is_none() => Some(unit),
            _ => None,
        }
    }

    /// True when the editor can add to / rewrite goals in this rule.
    ///
    /// The same predicate as [`interval`](Self::interval) being `Some`, spelled
    /// separately because it is a different *question* asked by a different
    /// caller: one wants the word, the other wants a yes/no. Should the editor
    /// ever learn to write a bounded header, this is the one place that changes.
    #[must_use]
    pub fn is_simple(&self) -> bool {
        self.interval().is_some()
    }

    /// The interval this rule steps by, **whatever its bounds**: one of the five
    /// units with no multiplier, `from`/`to` or not.
    ///
    /// The scenario editor's question, which differs from
    /// [`interval`](Self::interval)'s by exactly the bounds. That editor keeps
    /// `from` and `to` in fields of their own and rebuilds the whole expression
    /// as `WORD [from D] [to D]`, so `~ monthly from 2026-11-01` loses nothing
    /// when it is read as `monthly` plus a start — whereas the budget editor
    /// writes back the single word and would drop the bound.
    #[must_use]
    pub fn bounded_interval(&self) -> Option<PeriodExpr> {
        match self.kind {
            PeriodKind::Every {
                unit,
                multiplier: 1,
            } => Some(unit),
            _ => None,
        }
    }

    /// The interval words of [`raw`](Self::raw) — everything before its
    /// bounds clause, as written — when the rule's bounds can be rewritten
    /// around them; `None` when they cannot.
    ///
    /// They can whenever the words are a recurrence this engine understands:
    /// [`parse_period_spec`](crate::parse::parse_period_spec) only reaches one of
    /// those kinds after reading the bounds as a trailing `from D` / `to D`
    /// suffix, so cutting that suffix and writing a new one reads back as the
    /// same recurrence with the new bounds. They cannot for
    /// [`PeriodKind::Once`], whose bounds ARE the occurrence, nor for
    /// [`PeriodKind::Unsupported`], whose bounds were never read.
    ///
    /// Runs of whitespace between the words collapse to one space; hledger
    /// does not distinguish them.
    #[must_use]
    pub fn interval_words(&self) -> Option<String> {
        match self.kind {
            PeriodKind::Every { .. } | PeriodKind::Anchored { .. } | PeriodKind::Annual { .. } => {
                // The parser's own cut, not a scan for `from`/`to`: a bounds
                // clause can also be `in 2027`, `since D` or a bare
                // `2027-01..2027-04`.
                let head = crate::parse::period_head_len(&self.raw)?;
                let words: Vec<&str> = self.raw.split_whitespace().take(head).collect();
                Some(words.join(" "))
            }
            PeriodKind::Once | PeriodKind::Unsupported => None,
        }
    }
}

/// A `~ PERIODEXPR  [DESCRIPTION]` periodic transaction rule.
///
/// Its postings are parsed and balanced exactly like a normal transaction's (so
/// an elided balancing posting is inferred). The rule is stored apart from
/// [`Journal::transactions`] and is deliberately never surfaced through the wire
/// `/transactions` view — it supplies budget goals to the budget report, and its
/// position is what lets [`crate::periodic`] edit it in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriodicTransaction {
    /// The rule's recurrence, as written and as understood.
    ///
    /// A whole [`PeriodSpec`] rather than a [`PeriodExpr`] beside a bound: two
    /// fields that can disagree about the same fact are a bug waiting for a
    /// maintainer. Callers that only want "which of the five intervals is this"
    /// ask [`PeriodSpec::interval`].
    pub period: PeriodSpec,
    /// The rule description: the text after the period expression (separated by
    /// two-or-more spaces). `--budget=DESCPAT` matches a case-insensitive
    /// substring of it. Empty when the rule has no description.
    pub description: String,
    /// Raw header comment text, including a trailing newline, or empty — the
    /// same shape, and built by the same code, as [`Posting::comment`].
    ///
    /// hledger carries this onto every transaction a `~` rule forecasts, so it is
    /// the one thing a rule's header holds that nothing else can. Postings have
    /// always kept theirs; the rule keeping its own is the removal of an
    /// asymmetry, not a new feature.
    pub comment: String,
    /// Tags parsed from [`comment`](Self::comment), by the same rule as
    /// [`Posting::tags`] — so `; growth: 3%/yr` means the same thing on a rule
    /// header as it does on a posting line.
    pub tags: Vec<(String, String)>,
    /// The rule's postings, after amount inference/balancing.
    ///
    /// Except in a rule holding a balance assignment
    /// ([`Self::has_balance_assignments`]): an assignment's amount, and so
    /// the elided leg balancing it, depends on the running balance at each
    /// occurrence. Both are left EMPTY here and computed per generated
    /// transaction ([`crate::assignments::resolve_balance_assignments`]).
    pub postings: Vec<Posting>,
    /// The index in [`postings`](Self::postings) of the REGULAR posting whose
    /// amount was elided in the file and inferred by balancing, if any. Never
    /// a balance assignment, which states its own target.
    ///
    /// Inference erases the difference between a stated and an inferred
    /// amount, and a projection needs it: the elided posting IS the rule's
    /// counter-account, not a line of its own.
    pub elided: Option<usize>,
    /// `[first line, line after last posting]`, both at column 1, exactly as
    /// [`Transaction::source_span`] is defined — and relative to
    /// [`source_file`](Self::source_file), not to the main journal.
    ///
    /// A rule with no position could be reported but never edited: the budget
    /// editor has to be able to say *which* `~` block in *which* file a goal
    /// came from before it will rewrite a byte of it.
    pub source_span: (SourcePos, SourcePos),
    /// The resolved (absolute, canonicalized when it exists on disk) path of the
    /// file this rule was parsed from. Same meaning, and same purpose, as
    /// [`Transaction::source_file`].
    pub source_file: PathBuf,
}

impl PeriodicTransaction {
    /// Whether any posting is a balance assignment
    /// ([`Posting::is_balance_assignment`]), so each generated occurrence's
    /// amounts depend on the running balance at its date.
    #[must_use]
    pub fn has_balance_assignments(&self) -> bool {
        self.postings.iter().any(Posting::is_balance_assignment)
    }

    /// The mark, code and description [`Self::description`] holds, as
    /// hledger reads them: `~ monthly  ! (C1) rent` forecasts pending
    /// transactions with code `C1` described `rent`, and `--budget=DESCPAT`
    /// matches `rent` alone. Checked on hledger 2.0.99, 2026-12-19.
    #[must_use]
    pub fn header(&self) -> (Status, String, &str) {
        crate::parse::split_status_code(&self.description)
    }
}

/// A `P DATE COMMODITY PRICE` market-price directive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriceDirective {
    /// Price date.
    pub date: String,
    /// The commodity being priced.
    pub commodity: Commodity,
    /// The price amount.
    pub price: Amount,
    /// The resolved file this was declared in, like [`Transaction::source_file`].
    /// For a directive INFERRED from a cost annotation (never written to disk,
    /// never part of [`Journal::prices`]) this is the transaction's own file —
    /// the natural owner of a price it implies.
    pub source_file: PathBuf,
}

/// What one posting of an `=` auto-posting rule writes, relative to the
/// posting the rule matched (hledger's "Auto postings").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoAmount {
    /// `$2`, or `2` — used exactly as written. A bare number stays
    /// commodity-less: hledger 1.52's manual says it takes the matched
    /// posting's commodity, but the binary prints `2` beside a `$5` posting
    /// (verified 2026-10-28), and the binary is what users run.
    Fixed(Amount),
    /// `*0.1` — the matched amount multiplied, exactly (no rounding), its cost
    /// annotation with it. `*$0.1` / `*0.1 USD` also re-denominates the
    /// product in `commodity`, whose style it borrows.
    Scale {
        /// The multiplier.
        factor: Dec,
        /// The written commodity and its style, as a template; `None` keeps
        /// the matched posting's commodity.
        commodity: Option<Amount>,
    },
    /// No amount: it balances the rule's other generated postings of its own
    /// balance group (regular, or balanced-virtual), as hledger infers it.
    /// With a balance assertion it is an assignment instead
    /// ([`AutoPosting::is_balance_assignment`]).
    Inferred,
}

/// One posting line of an `=` rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoPosting {
    /// Its `*`/`!` marker.
    pub status: Status,
    /// Regular, `(virtual)` or `[balanced virtual]`.
    pub ptype: PostingType,
    /// The account as written. `%account` stands for the matched posting's.
    pub account: String,
    /// What it writes.
    pub amount: AutoAmount,
    /// A balance assertion written after the amount (`$1 = $5`, `*0.1 = $5`).
    /// Every posting the rule generates carries it, and it is checked there
    /// like any other assertion, as hledger does.
    pub balance_assertion: Option<BalanceAssertion>,
    /// Raw comment text, as [`Posting::comment`].
    pub comment: String,
    /// Its own tags.
    pub tags: Vec<(String, String)>,
}

impl AutoPosting {
    /// A posting with only a balance (`assets:cash  = $5`), like
    /// [`Posting::is_balance_assignment`]. hledger reads one, and refuses the
    /// journal under `--auto` once its rule matches a transaction.
    #[must_use]
    pub fn is_balance_assignment(&self) -> bool {
        self.amount == AutoAmount::Inferred && self.balance_assertion.is_some()
    }
}

/// An `= QUERY` auto-posting rule (hledger's "Auto postings"): wherever
/// `query` matches a posting, `postings` are added to that transaction right
/// below it. hledger applies rules only under `--auto`; Ledgeline applies a
/// projection scenario's rules to its forecast transactions always, and the
/// main journal's not yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoPostingRule {
    /// The query, as written and as understood. An unsupported one keeps the
    /// rule in the journal but never fires.
    pub query: crate::query::Query,
    /// Its postings, in file order.
    pub postings: Vec<AutoPosting>,
    /// Raw header comment text, as [`PeriodicTransaction::comment`].
    pub comment: String,
    /// The header comment's tags.
    pub tags: Vec<(String, String)>,
    /// The whole block exactly as written — the `=` line through its last
    /// posting or comment line, each ending in `\n`. What a projection
    /// scenario carries over the wire and writes back unchanged.
    pub raw: String,
    /// Header line to the line after the last one, as [`Transaction::source_span`].
    pub source_span: (SourcePos, SourcePos),
    /// The resolved file this rule was read from.
    pub source_file: PathBuf,
    /// The directives in force where it stands, which say how its amounts are
    /// read ([`crate::parse::JournalStyles::at_rule`]).
    pub read_under: ReadUnder,
}

impl AutoPostingRule {
    /// Why this rule never fires, or `None` when it can: its query can't be
    /// evaluated, or one of its postings is a balance assignment.
    #[must_use]
    pub fn unsupported(&self) -> Option<&str> {
        self.query.unsupported().or_else(|| {
            self.assigns_a_balance().then_some(
                "one of its postings has a balance but no amount, which hledger doesn't allow in a rule",
            )
        })
    }

    /// Whether one of its postings is a balance assignment.
    #[must_use]
    pub fn assigns_a_balance(&self) -> bool {
        self.postings.iter().any(AutoPosting::is_balance_assignment)
    }
}

/// The number directives in force at one place in a journal: a later
/// `decimal-mark ,` doesn't change how a rule above it is read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadUnder {
    /// The commodity styles declared by then, in declaration order.
    /// [`Journal::commodity_styles`] keeps only each commodity's last one.
    pub commodity_styles: Arc<[(Commodity, AmountStyle)]>,
    /// The `decimal-mark` directive's mark.
    pub decimal_mark: Option<char>,
    /// The `D` directive's commodity.
    pub default_commodity: Option<Commodity>,
}

/// A file the journal is read from that is not a journal: CSV data an
/// `include` names, or a rules file it is converted with
/// ([`Journal::data_files`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataFile {
    /// The file, as [`Transaction::source_file`] names one.
    pub path: PathBuf,
    /// For CSV data that was read, the rules file that converted it. `None`
    /// for a rules file, and for a file that is not there.
    pub rules: Option<PathBuf>,
}

/// A fully-parsed, balanced journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Journal {
    /// Absolute path recorded in source positions (environment-specific).
    pub source_name: String,
    /// Every file that fed this journal: the main file first, then each
    /// `include`d file in first-read order, each as a resolved (canonicalized
    /// when it exists on disk) absolute path, deduplicated. Unlike
    /// [`Transaction::source_file`], this also covers `include`d files that
    /// contribute only directives (no transactions), so a live-reload watcher
    /// can monitor the complete set of files the journal depends on.
    ///
    /// Journals only: every one of them can be written to. The CSV data and
    /// rules files an `include` reads are in [`Self::data_files`].
    pub source_files: Vec<PathBuf>,
    /// The CSV data and rules files the journal's `include`s read, each once,
    /// in first-read order — and those they look for and don't find (a
    /// missing `x.csv.rules`), so a watcher sees them appear.
    ///
    /// The transactions made from CSV data are in [`Self::transactions`] like
    /// any other, with the CSV file as their [`Transaction::source_file`] and
    /// their record's lines as their span, as hledger 2 reports them. They
    /// are generated, so nothing may edit them ([`Self::csv_data`]).
    pub data_files: Vec<DataFile>,
    /// Transactions in file order.
    pub transactions: Vec<Transaction>,
    /// Transactions read from `include`d timedot and timeclock files, as
    /// hledger makes them: one per timedot date line, one per day of
    /// a timeclock session, each cleared, with unbalanced virtual postings in
    /// no commodity (`h` for timeclock). Each one's [`Transaction::index`] is
    /// the number of [`Self::transactions`] read before it, so the two lists
    /// interleave back into the order hledger read them in (a time entry
    /// with index `n` comes after transaction `n` and before `n + 1`; time
    /// entries with the same index keep their own order).
    ///
    /// **Never** merged into [`Self::transactions`]: hours are not money, so
    /// no money report, no wire view and no editor ever sees them, and a user
    /// who includes their time roll-up in the books still has working books.
    pub time_transactions: Vec<Transaction>,
    /// Periodic (`~`) transaction rules in file order. Kept out of
    /// `transactions` (and thus the wire `/transactions` view); consumed only by
    /// the budget report.
    pub periodic_transactions: Vec<PeriodicTransaction>,
    /// `= QUERY` auto-posting rules in file order. Parsed, carried and shown;
    /// applied only where [`AutoPostingRule`] says.
    pub auto_rules: Vec<AutoPostingRule>,
    /// Account declarations, one per account, in first-declaration order: a
    /// repeated `account` directive is merged into the account's first
    /// ([`AccountDeclaration::repeats`]).
    pub accounts: Vec<AccountDeclaration>,
    /// `alias` directives in file order, every one recorded (applied ones and
    /// any Ledgeline could not apply alike) — see [`AliasDirective`].
    pub aliases: Vec<AliasDirective>,
    /// Declared display style per commodity, one entry per commodity in
    /// first-declaration order: the LAST declaration that gave a style, as
    /// hledger 2 merges repeated `commodity`/`D` directives. It styles every
    /// amount of that commodity, wherever in the file tree it was written
    /// (`parse::semantics`).
    pub commodity_styles: Vec<(Commodity, AmountStyle)>,
    /// Tags declared on `commodity` directives, one entry per commodity in
    /// first-declaration order, each holding every declaration's tags with the
    /// latest declaration's first (hledger 2 merges them; the later value of a
    /// tag takes precedence and the earlier stays queryable). hledger
    /// propagates these to the `ptags` of postings whose amounts use that
    /// commodity (account and posting tags of the same name take precedence).
    pub commodity_tags: Vec<(Commodity, Vec<(String, String)>)>,
    /// `alias:` tags on `commodity` directives, in declaration order. Applied:
    /// every amount written with an alias reads as the canonical commodity
    /// (`parse::semantics`). An alias hledger 2 refuses stays listed here, with
    /// a strict-syntax finding, and is not applied.
    pub commodity_aliases: Vec<CommodityAlias>,
    /// Every commodity a `commodity` directive declares, each once, in
    /// first-declaration order: what `hledger check commodities` accepts
    /// ([`crate::hledger_check`]). Neither [`Self::commodity_styles`] nor
    /// [`Self::default_commodity`] can say: a symbol-only `commodity EUR`
    /// declares without a style, and a `D $1,000.00` styles bare numbers
    /// without declaring `$` (verified on hledger 2.0.99).
    pub declared_commodities: Vec<Commodity>,
    /// hledger 2 `assert` directives, in file order. Checked as diagnostics
    /// by [`crate::assert_rules`].
    pub assert_rules: Vec<AssertRule>,
    /// What the parser read but hledger 2 would refuse or read differently,
    /// in file order — surfaced as diagnostics, like a failed balance
    /// assertion, never as a refusal to open.
    pub findings: Vec<ParseFinding>,
    /// Market-price directives, compact and shared ([`PriceTable`]).
    pub prices: crate::price_table::PriceTable,
    /// The commodity declared by a `D AMOUNT` default-commodity directive (the
    /// last one wins), if any.
    ///
    /// hledger uses it only to give bare-number amounts a commodity, which the
    /// parser already does. It is kept here because it is also the one place a
    /// journal states, in the author's own words, which commodity it is
    /// denominated in — so a report that has to pick a single valuation
    /// commodity can prefer it over guessing from price-directive frequency
    /// (see `holdings::HoldingsScope::value_in`).
    pub default_commodity: Option<Commodity>,
    /// The `decimal-mark` directive in force when the parse ended, if any:
    /// the mark a bare number appended to the journal is read with (see
    /// [`crate::parse::JournalStyles`]).
    pub decimal_mark: Option<char>,
    /// The MAIN file's leading comment: the text of its first non-empty line
    /// when that line is a comment, with the marker and surrounding whitespace
    /// stripped. `None` when the file opens with anything else.
    ///
    /// The parser discards every other comment that is not attached to a
    /// transaction, posting or declaration. This one is retained because it is
    /// the one place a journal states, in the author's own words, WHOSE books
    /// it is — `; Acme Books`, `; Personal ledger 2026`. Every other fact about
    /// a journal is derived from its ledger; this is the file's own label for
    /// itself, and it is what [`crate::title`] prefers over anything guessed
    /// from a path.
    ///
    /// Only the main file contributes. An `include`d file's header describes
    /// that file, not the journal the user opened.
    pub leading_comment: Option<String>,
    /// Set by [`crate::commands::load()`] on a journal of several `-f` files,
    /// `None` on any other: every account's type as those files give it.
    /// hledger works out types and tags in each file before joining them, so
    /// [`Self::accounts`] can't give them here. When it is set, each posting
    /// holds the tags its own file's declarations give it in its
    /// [`Posting::tags`], and gets no others.
    pub joined_types: Option<Arc<crate::lots::config::NamedTypes>>,
}

impl Journal {
    /// A copy of everything but the transactions, for a journal of the same
    /// declarations and prices over others: copying a journal's own only to
    /// replace them is most of the cost of copying it.
    #[must_use]
    pub fn without_transactions(&self) -> Self {
        Self {
            transactions: Vec::new(),
            source_name: self.source_name.clone(),
            source_files: self.source_files.clone(),
            data_files: self.data_files.clone(),
            time_transactions: self.time_transactions.clone(),
            periodic_transactions: self.periodic_transactions.clone(),
            auto_rules: self.auto_rules.clone(),
            accounts: self.accounts.clone(),
            aliases: self.aliases.clone(),
            commodity_styles: self.commodity_styles.clone(),
            commodity_tags: self.commodity_tags.clone(),
            commodity_aliases: self.commodity_aliases.clone(),
            declared_commodities: self.declared_commodities.clone(),
            assert_rules: self.assert_rules.clone(),
            findings: self.findings.clone(),
            prices: self.prices.clone(),
            default_commodity: self.default_commodity.clone(),
            decimal_mark: self.decimal_mark,
            leading_comment: self.leading_comment.clone(),
            joined_types: self.joined_types.clone(),
        }
    }

    /// The CSV data file `file` is, when transactions were read from it: the
    /// one question to ask before writing to a transaction's file. An entry
    /// from CSV data is made afresh on every read, so it is read-only.
    #[must_use]
    pub fn csv_data(&self, file: &std::path::Path) -> Option<&DataFile> {
        self.data_files
            .iter()
            .find(|data| data.rules.is_some() && data.path == file)
    }

    /// Whether `transaction` was made from a row of an included CSV file.
    #[must_use]
    pub fn is_from_csv(&self, transaction: &Transaction) -> bool {
        self.csv_data(&transaction.source_file).is_some()
    }

    /// The first file an `include` names that hledger may read and the parse
    /// would not ([`FindingKind::CsvUnread`], [`FindingKind::IncludeSkipped`]).
    /// Its transactions are missing, so no total over the rest is the books'.
    #[must_use]
    pub fn unread_data(&self) -> Option<&ParseFinding> {
        self.findings.iter().find(|finding| {
            matches!(
                finding.kind,
                FindingKind::CsvUnread | FindingKind::IncludeSkipped
            )
        })
    }

    /// Why these books are never to be handed to hledger: an `include` whose
    /// file the parse didn't read, for any reason. A rules file may hold a
    /// command (`source … |`), which hledger would run, and only a file that
    /// was read is known to hold none. That goes for
    /// [`FindingKind::CsvInclude`] as well: hledger is expected to refuse
    /// those, but nothing here may depend on it.
    #[must_use]
    pub fn unsafe_for_hledger(&self) -> Option<&ParseFinding> {
        self.findings.iter().find(|finding| {
            matches!(
                finding.kind,
                FindingKind::CsvInclude | FindingKind::CsvUnread | FindingKind::IncludeSkipped
            )
        })
    }

    /// Whether hledger may be handed the books at `main` as they are on disk
    /// now: they parse, and nothing in them is [`Self::unsafe_for_hledger`].
    /// To be asked right before a run: books held open may have changed since
    /// they were read.
    #[must_use]
    pub fn on_disk_is_safe_for_hledger(
        vault: &dyn crate::vault::Vault,
        main: &crate::vault::VaultPath,
    ) -> bool {
        crate::parse::parse_journal_in(vault, main, &std::collections::HashMap::new())
            .is_ok_and(|parsed| parsed.journal.unsafe_for_hledger().is_none())
    }

    /// Every file whose contents this journal depends on: its journals, then
    /// its [`Self::data_files`]. What a watcher watches.
    pub fn dependencies(&self) -> impl Iterator<Item = &PathBuf> {
        self.source_files
            .iter()
            .chain(self.data_files.iter().map(|data| &data.path))
    }

    /// Look up the declared tags for an exact account name.
    #[must_use]
    pub fn account_tags(&self, account: &str) -> Option<&[(String, String)]> {
        self.accounts
            .iter()
            .find(|decl| decl.name.0 == account)
            .map(|decl| decl.tags.as_slice())
    }

    /// The aliases still in force where a new entry would be appended, in file
    /// order — i.e. every one whose scope was not closed by an `end aliases`.
    ///
    /// This is the set the import pipeline forwards as `--alias`, and the rule
    /// is chosen to match what the user would get by *typing* the transaction
    /// instead of importing it: `hledger import` appends, and an alias in force
    /// at the append point is one that would have applied to it.
    ///
    /// Scope is honoured per file only as far as `end aliases`. Ledgeline does
    /// **not** work out whether an alias declared in one file would reach the
    /// particular file an import writes to, because `--alias` has no per-file
    /// form to express that with — so the set is journal-wide, and the UI shows
    /// it rather than applying it invisibly.
    pub fn aliases_in_force(&self) -> impl Iterator<Item = &AliasDirective> {
        self.aliases.iter().filter(|alias| !alias.ended)
    }
}
