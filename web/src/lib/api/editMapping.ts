// Pure mappers between the journal domain model and the native write-path wire
// bodies (see native.ts). No Svelte/DOM imports so vitest runs these in node.
//
// Two directions:
//   - domain Transaction → an editable TxnForm (popup prefill), and TxnForm →
//     the whole-transaction AddTransactionBody used by BOTH add (POST) and
//     replace (PUT); plus minimal client-side validation.
//   - surgical PATCH bodies from a single changed field (description, or a
//     recategorized account) — the inline-edit path.
//
// Amounts: the popup edits a plain decimal STRING and a commodity; the exact
// Dec is parsed from the string (its fractional-digit count IS the precision),
// so a value the user did not touch round-trips bit-for-bit. Commodity display
// style is NOT sent — the engine infers it from the journal when rendering.

import type {Dec} from "#lib/domain/money.js";
import type {Amount, AmountLot, ISODate, Posting, Transaction, TxnStatus} from "#lib/domain/types.js";
import {isGeneratedPosting} from "#lib/journal/rowModel.js";
import type {ReviewForm} from "#lib/review/types.js";
import {isIsoDate} from "#lib/url/params.js";
import type {
    AddTransactionBody,
    InsertPosition,
    PatchTransactionBody,
    WireBalanceAssertion,
    WireCost,
    WireDec,
    WireEditOp,
    WireLot,
    WirePostingAmount,
    WirePostingInput,
    WirePostingType,
} from "./native";

// ---------------------------------------------------------------------------
// Dec ⇆ wire / display string
// ---------------------------------------------------------------------------

/** Exact Dec → the wire's string-mantissa form. */
export function encodeDec(d: Dec): WireDec {
    return {mantissa: d.m.toString(), places: d.p};
}

// ---------------------------------------------------------------------------
// Decimal marks
// ---------------------------------------------------------------------------

/** The two decimal marks hledger knows. */
export type DecimalMark = "." | ",";

/** Each commodity's decimal mark, and the journal's (its dominant commodity's): set by the journal store on every load. */
let commodityMarks: ReadonlyMap<string, DecimalMark> = new Map();
let journalMark: DecimalMark = ".";

/**
 * Record the open journal's decimal marks: `styles` per commodity (the
 * engine's report styles) and the dominant commodity's as the journal's.
 * Amount inputs are read and prefilled in these marks.
 */
export function setInputMarks(styles: ReadonlyMap<string, {decimalPoint: string}>, dominant: string): void {
    const marks = new Map<string, DecimalMark>();
    for (const [commodity, style] of styles) marks.set(commodity, style.decimalPoint === "," ? "," : ".");
    commodityMarks = marks;
    journalMark = marks.get(dominant) ?? ".";
}

/** The decimal mark amounts in `commodity` are written with: its own, else the journal's. */
export function markFor(commodity?: string): DecimalMark {
    const key = commodity?.trim() ?? "";
    return (key === "" ? undefined : commodityMarks.get(key)) ?? journalMark;
}

/**
 * Exact Dec → a plain decimal string for an input field, in `mark` (no
 * grouping, no rounding — unlike formatDec which caps at 2 places).
 * `{m: 5624n, p: 2}` → "56.24", or "56,24" with `,`.
 */
export function decToInput(d: Dec, mark: DecimalMark = journalMark): string {
    const negative = d.m < 0n;
    const digits = (negative ? -d.m : d.m).toString();
    const sign = negative ? "-" : "";
    if (d.p === 0) return sign + digits;
    const padded = digits.padStart(d.p + 1, "0");
    const intPart = padded.slice(0, padded.length - d.p);
    const fracPart = padded.slice(padded.length - d.p);
    return `${sign}${intPart}${mark}${fracPart}`;
}

/** Whether `whole` is digits grouped by `separator` as thousands: 1–3 digits, then groups of exactly 3. */
function wellGrouped(whole: string, separator: string): boolean {
    const [first = "", ...rest] = whole.split(separator);
    return /^\d{1,3}$/.test(first) && rest.every((group) => /^\d{3}$/.test(group));
}

type AmountRead = {dec: Dec} | {problem: string} | null;

/** {@link parseAmountInput}'s reading, or why `raw` can't be read (`null`: blank). */
function readAmount(raw: string, mark: DecimalMark): AmountRead {
    const s = raw.trim().replace(/[\s\u00a0\u202f]/g, "");
    if (s === "" || s === "-" || s === "+") return null;
    const signed = /^([+-]?)([\d.,]*)$/.exec(s);
    if (signed === null) return {problem: `"${raw.trim()}" is not a valid amount.`};
    const body = signed[2] ?? "";
    const other = mark === "." ? "," : ".";
    const ambiguous = {
        problem: `"${raw.trim()}" could be read two ways. This journal writes "${mark}" as the decimal mark, so write it like 1${other}234${mark}50, or without the "${other}".`,
    };
    const lastDot = body.lastIndexOf(".");
    const lastComma = body.lastIndexOf(",");
    let decimal: string | null = null;
    if (lastDot >= 0 && lastComma >= 0) {
        // Both marks: the last one is the decimal mark, once, and the other
        // groups thousands before it (`1,234.50`, `1.234,50`).
        decimal = lastDot > lastComma ? "." : ",";
    } else if (lastDot >= 0 || lastComma >= 0) {
        const separator = lastDot >= 0 ? "." : ",";
        const count = body.split(separator).length - 1;
        const [whole = "", fraction = ""] = body.split(separator);
        if (count > 1) decimal = null;
        // One separator not followed by exactly three digits can't group
        // thousands: it is the decimal mark, in either journal (`12,50`,
        // `1.5`). Nor can one after a whole part of `0`, a leading zero or
        // more than three digits (`0.125`, `1234.567`).
        else if (fraction.length !== 3 || whole === "" || whole.startsWith("0") || whole.length > 3) decimal = separator;
        // `1,234` / `1.234`: the journal's mark decides.
        else decimal = separator === mark ? separator : null;
    }
    const at = decimal === null ? -1 : body.lastIndexOf(decimal);
    const whole = at < 0 ? body : body.slice(0, at);
    const fraction = at < 0 ? "" : body.slice(at + 1);
    // The grouping separator: the other mark, or with no decimal mark the
    // one the whole part has.
    const group = decimal === "." ? "," : decimal === "," ? "." : whole.includes(",") ? "," : ".";
    // A separator after the decimal mark, or a second decimal mark.
    if (!/^\d*$/.test(fraction) || (decimal !== null && whole.includes(decimal))) return ambiguous;
    if (whole.includes(group) && !wellGrouped(whole, group)) return ambiguous;
    const wholeDigits = whole.split(group).join("");
    if (!/^\d*$/.test(wholeDigits)) return ambiguous;
    if (wholeDigits === "" && fraction === "") return {problem: `"${raw.trim()}" is not a valid amount.`};
    const digits = (wholeDigits + fraction).replace(/^0+(?=\d)/, "");
    const sign = signed[1] === "-" ? -1n : 1n;
    return {dec: {m: sign * BigInt(digits === "" ? "0" : digits), p: fraction.length}};
}

/**
 * Parse a user-typed amount into an exact Dec, or null when it isn't one.
 *
 * Either mark reads as the decimal mark wherever only one reading is
 * possible: `12,50` and `12.50` are both 12.5, and `1,234.50` and
 * `1.234,50` both 1234.5. `mark` (the commodity's or journal's, see
 * {@link markFor}) decides the one case that could go either way, a single
 * separator before exactly three digits: `1,234` is 1234 in a `.` journal
 * and 1.234 in a `,` one. Spaces are digit grouping. Grouping that isn't in
 * threes (`12,34,567`) is refused rather than guessed; it used to be
 * stripped, so `12,50` in a decimal-comma journal was 1250.
 *
 * The fractional-digit count becomes the Dec's precision. An empty or
 * sign-only string is null — that's how the popup marks a posting's
 * elided/inferred leg; {@link amountInputProblem} says why anything else is.
 */
export function parseAmountInput(raw: string, mark: DecimalMark = journalMark): Dec | null {
    const read = readAmount(raw, mark);
    return read !== null && "dec" in read ? read.dec : null;
}

/** Why `raw` isn't an amount {@link parseAmountInput} reads, for a message; null when it is one or is blank. */
export function amountInputProblem(raw: string, mark: DecimalMark = journalMark): string | null {
    const read = readAmount(raw, mark);
    return read !== null && "problem" in read ? read.problem : null;
}

// ---------------------------------------------------------------------------
// Popup form model
// ---------------------------------------------------------------------------

/**
 * A posting amount's lot as the editor holds it: each part as
 * typed, `""` for a part left out. Every part blank is `{}`, the empty
 * selector (on a sale: let the reduction method choose, where no `lots:`
 * tag covers the commodity).
 */
export interface LotForm {
    /** The lot's acquisition date, `YYYY-MM-DD`; blank: the entry's own date. */
    date: string;
    label: string;
    /** The cost basis as typed, per unit unless `total`. */
    cost: string;
    /** The cost's commodity; blank falls back to the journal's default. */
    costCommodity: string;
    /** The file writes the cost as a total (`{{$500}}`): kept that way. */
    total: boolean;
}

/** A blank lot, its cost in `commodity`. */
export function emptyLot(commodity: string): LotForm {
    return {date: "", label: "", cost: "", costCommodity: commodity, total: false};
}

/** A lot annotation → the editor's form. */
export function lotToForm(lot: AmountLot, fallbackCommodity: string): LotForm {
    return {
        date: lot.date ?? "",
        label: lot.label ?? "",
        cost: lot.cost === undefined ? "" : decToInput(lot.cost.qty, markFor(lot.cost.commodity)),
        costCommodity: lot.cost?.commodity ?? fallbackCommodity,
        total: lot.cost !== undefined && !lot.cost.per,
    };
}

/** The editor's lot → the write wire's. A part left blank is left out; a cost that is not a number is too (`validateForm` says so first). */
export function lotToWire(lot: LotForm, fallbackCommodity: string): WireLot {
    const wire: WireLot = {};
    if (lot.date.trim() !== "") wire.date = lot.date.trim();
    if (lot.label.trim() !== "") wire.label = lot.label.trim();
    const costCommodity = lot.costCommodity.trim() || fallbackCommodity;
    const cost = parseAmountInput(lot.cost, markFor(costCommodity));
    if (cost !== null) {
        wire.cost = {kind: lot.total ? "total" : "unit", amount: {commodity: lot.costCommodity.trim() || fallbackCommodity, quantity: encodeDec(cost)}};
    }
    return wire;
}

/** A lot as the journal writes it, for a summary line: `{2026-01-15, "L1", $50}`. */
export function lotLabel(lot: LotForm, fallbackCommodity: string): string {
    const parts: string[] = [];
    if (lot.date.trim() !== "") parts.push(lot.date.trim());
    if (lot.label.trim() !== "") parts.push(`"${lot.label.trim()}"`);
    const costCommodity = lot.costCommodity.trim() || fallbackCommodity;
    const mark = markFor(costCommodity);
    const cost = parseAmountInput(lot.cost, mark);
    if (cost !== null) parts.push(`${costCommodity}${decToInput(cost, mark)}`);
    const body = parts.join(", ");
    return lot.total && cost !== null ? `{{${body}}}` : `{${body}}`;
}

/** One editable posting row: account + an optional amount string + commodity. */
export interface PostingForm {
    account: string;
    amount: string;
    commodity: string;
    /** Per-posting status (`*`/`!`), independent of the transaction status. */
    status: TxnStatus;
    comment: string;
    /** A cost annotation carried through from an edited transaction (the popup preserves but doesn't edit it). */
    cost: WireCost | null;
    /**
     * Real / virtual `(a)` / balanced-virtual `[a]`, carried through from an
     * edited transaction (preserved, not edited — same contract as `cost`).
     *
     * Losing this is not cosmetic: a `[budget:env]` envelope leg rewritten as a
     * real posting moves money onto the balance sheet that was never there. New
     * rows start `"regular"`, which is what the popup can express.
     */
    type: WirePostingType;
    /**
     * A `=`/`==` balance assertion carried through from an edited transaction
     * (preserved, not edited). It is the account's reconciliation anchor — once
     * dropped from the file it cannot be recovered.
     */
    balanceAssertion: WireBalanceAssertion | null;
    /**
     * The file writes this posting with NO amount: `amount`
     * starts blank, and a blank amount is written back blank, so the leg keeps
     * auto-balancing. Typing an amount writes it out. Absent on new rows.
     */
    elided?: boolean;
    /**
     * What the engine inferred for an elided leg, as input text (`"-6.75"`),
     * for a placeholder: `amount` itself stays blank. `""` when the inferred
     * amount is not one commodity. Absent on rows that are not elided.
     */
    inferred?: string;
    /**
     * The amount's lot, or `null` for none. Prefilled from what
     * the file writes; the lot editor changes it. Absent is `null` (rows built
     * before lot editing).
     */
    lot?: LotForm | null;
}

/** The whole-transaction popup form (add-blank or edit-prefilled). */
export interface TxnForm {
    date: string;
    /** Optional secondary/auxiliary date (hledger `date2`); "" when unset. */
    date2: string;
    status: TxnStatus;
    code: string;
    description: string;
    /**
     * The transaction's full comment text. hledger tags ARE comment text
     * (`key:value`), so this single field doubles as the tags editor — it
     * carries and round-trips any inline tags verbatim.
     */
    comment: string;
    postings: PostingForm[];
}

/** A blank posting row seeded with the journal's dominant commodity. */
export function emptyPosting(defaultCommodity: string): PostingForm {
    return {account: "", amount: "", commodity: defaultCommodity, status: "unmarked", comment: "", cost: null, type: "regular", balanceAssertion: null};
}

/** A blank two-row form for ADD (today's date, unmarked, dominant commodity). */
export function blankForm(today: string, defaultCommodity: string): TxnForm {
    return {
        date: today,
        date2: "",
        status: "unmarked",
        code: "",
        description: "",
        comment: "",
        postings: [emptyPosting(defaultCommodity), emptyPosting(defaultCommodity)],
    };
}

function costToWire(cost: NonNullable<Amount["cost"]>): WireCost {
    return {kind: cost.per ? "unit" : "total", amount: {commodity: cost.commodity, quantity: encodeDec(cost.qty)}};
}

/** Domain assertion → the write wire's shape (the asserted amount never carries a cost). */
function assertionToWire(assertion: NonNullable<Posting["balanceAssertion"]>): WireBalanceAssertion {
    return {
        amount: {commodity: assertion.amount.commodity, quantity: encodeDec(assertion.amount.qty)},
        inclusive: assertion.inclusive,
        total: assertion.total,
    };
}

/** A balance assertion as the journal writes it, e.g. `== $500.00` or `=* 10 EUR`. */
export function assertionLabel(assertion: WireBalanceAssertion): string {
    const op = `${assertion.total ? "==" : "="}${assertion.inclusive ? "*" : ""}`;
    const qty = decToInput({m: BigInt(assertion.amount.quantity.mantissa), p: assertion.amount.quantity.places}, markFor(assertion.amount.commodity));
    return `${op} ${assertion.amount.commodity}${qty}`;
}

function postingToForm(posting: Posting): PostingForm {
    // What the file writes: a lot posting's served amounts may carry an
    // inferred basis or `@`, or a transfer's quantity with its fee split off.
    // Sending those back would write them.
    const first = (posting.elided === true ? undefined : posting.written?.[0]) ?? posting.amounts[0];
    const row: PostingForm = {
        account: posting.account,
        // An elided leg stays blank: prefilling the inferred value would
        // write it out on save and stop the leg auto-balancing.
        amount: first === undefined || posting.elided === true ? "" : decToInput(first.qty, markFor(first.commodity)),
        commodity: first === undefined ? "" : first.commodity,
        status: posting.status,
        comment: posting.comment,
        cost: first?.cost !== undefined ? costToWire(first.cost) : null,
        type: posting.type ?? "regular",
        balanceAssertion: posting.balanceAssertion !== undefined ? assertionToWire(posting.balanceAssertion) : null,
    };
    if (posting.elided !== true && first?.lot !== undefined) row.lot = lotToForm(first.lot, first.cost?.commodity ?? "");
    if (posting.elided === true) {
        row.elided = true;
        row.inferred = first !== undefined && posting.amounts.length === 1 ? decToInput(first.qty, markFor(first.commodity)) : "";
    }
    return row;
}

/**
 * Prefill the popup form from an existing transaction (EDIT-ALL → PUT). `date2`
 * defaults to "" when the txn has no secondary date; `comment` carries the
 * transaction's FULL comment text (tags included) so nothing is lost on save.
 * An elided posting's amount is left blank (see `PostingForm.elided`).
 */
export function txnToForm(txn: Transaction): TxnForm {
    return {
        date: txn.date,
        date2: txn.date2 ?? "",
        status: txn.status,
        code: txn.code,
        description: txn.description,
        comment: txn.comment,
        // Only the postings the file writes. A posting an `=` rule generated is
        // the rule's output, re-made on every read; writing it back would make
        // it a real posting the rule then adds to a second time. Lot
        // tracking's inferred gain legs and fee splits likewise. The
        // modal lists them read-only below the form instead.
        postings: txn.postings.filter((posting) => !isGeneratedPosting(posting)).map(postingToForm),
    };
}

/**
 * Form → the whole-transaction wire body (shared by ADD and REPLACE). Rows with
 * a blank account are dropped; a row with a blank/invalid amount becomes the
 * elided leg (no `amount` field) — which is how an untouched elided leg stays
 * elided through a re-render, while one whose amount the user typed is
 * written out. Optional string fields are omitted when empty so the body stays
 * minimal. Comments lose only their trailing whitespace: a comment that starts
 * on its own `;` line (a leading `\n`) keeps it, and stays there.
 *
 * A row with an amount but a cleared commodity takes `defaultCommodity` (the
 * journal's dominant commodity, `$` for an empty journal). That is `""` only
 * in books written in bare numbers, where a bare number is what the journal
 * means; elsewhere it stays a symbol, because a bare number re-parses under a
 * journal `D` default-commodity directive (or is inferred) to a different
 * commodity/precision, which the engine's round-trip guard would reject.
 *
 * `type` and `balanceAssertion` are echoed back verbatim. The engine writes a
 * posting exactly as it is sent, so NOT sending them is what erased balance
 * assertions and rewrote `[balanced-virtual]` legs as real postings on every
 * save (DL-2). `type` is omitted when `"regular"` (the engine's default) purely
 * to keep the body minimal; the assertion rides only a row that still has an
 * amount, because an assertion cannot be written on the inferred leg —
 * `validateForm` refuses that combination rather than let it drop silently —
 * except on a leg the file already writes blank with an assertion
 * (`assets:cash  = $99.00`), which goes back exactly so.
 */
export function formToBody(form: TxnForm, defaultCommodity: string, position?: InsertPosition): AddTransactionBody {
    const fallbackCommodity = defaultCommodity.trim();
    const postings: WirePostingInput[] = [];
    for (const row of form.postings) {
        const account = row.account.trim();
        if (account === "") continue;
        const posting: WirePostingInput = {account};
        if (row.status !== "unmarked") posting.status = row.status;
        if (row.comment.trim() !== "") posting.comment = row.comment.trimEnd();
        if (row.type !== "regular") posting.type = row.type;
        const commodity = row.commodity.trim() || fallbackCommodity;
        const qty = parseAmountInput(row.amount, markFor(commodity));
        if (qty !== null) {
            const amount: WirePostingAmount = {commodity, quantity: encodeDec(qty)};
            if (row.cost !== null) amount.cost = row.cost;
            if (row.lot !== undefined && row.lot !== null) amount.lot = lotToWire(row.lot, fallbackCommodity);
            posting.amount = amount;
        }
        if (row.balanceAssertion !== null && (qty !== null || row.elided === true)) posting.balanceAssertion = row.balanceAssertion;
        postings.push(posting);
    }
    const body: AddTransactionBody = {date: form.date.trim(), postings};
    // A form that holds lots states every one: `lot` when an
    // amount has one, none otherwise, so a lot the user removed stays
    // removed. A form that never had a lot sends the body it always did.
    if (form.postings.some((row) => row.lot !== undefined)) body.lotsAsSent = true;
    if (form.date2.trim() !== "") body.date2 = form.date2.trim();
    if (form.status !== "unmarked") body.status = form.status;
    if (form.code.trim() !== "") body.code = form.code.trim();
    if (form.description.trim() !== "") body.description = form.description.trim();
    if (form.comment.trim() !== "") body.comment = form.comment.trimEnd();
    if (position !== undefined) body.position = position;
    return body;
}

/**
 * Minimal client-side gate (the engine does the real balancing/validation and
 * returns a 400 message): a valid date and at least one posting with an
 * account; any non-blank amount must parse. Returns human messages ([] = ok).
 *
 * It also refuses to submit a row whose balance assertion would be dropped.
 * An assertion can only be written next to an amount, so blanking the amount of
 * an asserted posting would silently discard its reconciliation anchor — the
 * DL-2 failure, arrived at from the other direction. Destroying an anchor has
 * to be a deliberate act (the popup's "remove" control), never a side effect of
 * clearing a number. A leg the FILE already writes blank with an assertion
 * (`elided`) is fine: it goes back exactly as it was.
 */
export function validateForm(form: TxnForm): string[] {
    const errors: string[] = [];
    const date = form.date.trim();
    if (date === "") errors.push("A date is required.");
    else if (!isIsoDate(date)) errors.push("The date must be in YYYY-MM-DD form.");
    const withAccount = form.postings.filter((p) => p.account.trim() !== "");
    if (withAccount.length === 0) errors.push("Add at least one posting with an account.");
    for (const row of withAccount) {
        const problem = amountInputProblem(row.amount, markFor(row.commodity));
        if (problem !== null) errors.push(problem);
        if (row.balanceAssertion !== null && parseAmountInput(row.amount) === null && row.elided !== true) {
            errors.push(`"${row.account.trim()}" has a balance assertion, which needs an amount on that posting — give it an amount, or remove the assertion.`);
        }
        if (row.lot !== undefined && row.lot !== null) errors.push(...lotErrors(row.account.trim(), row.amount, row.lot));
    }
    return errors;
}

/** A real calendar date in `YYYY-MM-DD` form (`2026-02-30` is not). */
function isCalendarDate(value: string): boolean {
    if (!isIsoDate(value)) return false;
    const [y, m, d] = value.split("-").map(Number);
    const at = new Date(Date.UTC(y, m - 1, d));
    return at.getUTCFullYear() === y && at.getUTCMonth() === m - 1 && at.getUTCDate() === d;
}

/** What is wrong with a posting's lot, as hledger would refuse it. */
export function lotErrors(account: string, amount: string, lot: LotForm): string[] {
    const errors: string[] = [];
    if (parseAmountInput(amount) === null) errors.push(`"${account}" has a lot, which needs an amount on that posting — give it an amount, or remove the lot.`);
    if (lot.date.trim() !== "" && !isCalendarDate(lot.date.trim())) errors.push(`The lot date on "${account}" must be a date in YYYY-MM-DD form.`);
    const label = lot.label.trim();
    if (label.includes('"') || [...label].some((c) => c.charCodeAt(0) < 32))
        errors.push(`The lot label on "${account}" can't contain double quotes or line breaks.`);
    if (lot.cost.trim() !== "") {
        const mark = markFor(lot.costCommodity);
        const cost = parseAmountInput(lot.cost, mark);
        const ambiguous = /^[+-]?[\d.,\s]+$/.test(lot.cost.trim()) ? amountInputProblem(lot.cost, mark) : null;
        if (cost === null)
            errors.push(
                ambiguous !== null ? `The lot cost on "${account}": ${ambiguous}` : `The lot cost "${lot.cost}" on "${account}" is not a valid amount.`
            );
        else if (cost.m < 0n) errors.push(`The lot cost on "${account}" can't be negative.`);
    }
    return errors;
}

// ---------------------------------------------------------------------------
// Surgical PATCH builders (inline edits)
// ---------------------------------------------------------------------------

/** PATCH body for a description-only change. */
export function descriptionPatch(description: string): PatchTransactionBody {
    return {description};
}

/** PATCH body for a status-only change (the inline cleared/pending toggle). */
export function statusPatch(status: TxnStatus): PatchTransactionBody {
    return {status};
}

/**
 * 0-based positions of the WRITTEN postings whose account equals `account`.
 *
 * Positions count every posting as served — generated ones included — because
 * that is what the engine's PATCH addresses: it maps a served position to the
 * file's line itself, and refuses (409) one that lands on a generated posting.
 * So a generated posting on the same account is skipped here, never
 * renumbered around.
 */
export function postingIndicesForAccount(txn: Transaction, account: string): number[] {
    const indices: number[] = [];
    txn.postings.forEach((posting, index) => {
        if (posting.account === account && !isGeneratedPosting(posting)) indices.push(index);
    });
    return indices;
}

/**
 * PATCH body recategorizing every posting currently on `oldAccount` to
 * `newAccount` (usually one — clicking an account chip in the journal). Empty
 * `postings` when the old account isn't found (caller should skip the request).
 */
export function accountPatch(txn: Transaction, oldAccount: string, newAccount: string): PatchTransactionBody {
    return {postings: postingIndicesForAccount(txn, oldAccount).map((index) => ({index, account: newAccount}))};
}

// ---------------------------------------------------------------------------
// Review card → batch ops
// ---------------------------------------------------------------------------

/** The tag a reviewed transaction carries. */
export const REVIEWED_TAG = "reviewed";
/** The tag a rename from the review card records the ORIGINAL similarity key in. */
export const PAYEE_KEY_TAG = "payee-key";

/**
 * Tags the card never shows as chips: hledger's hidden twins (`_name`) and
 * the ones `--auto` and the forecast stamp on a transaction at read time,
 * which are not in the file to edit.
 */
const MACHINE_TAGS: ReadonlySet<string> = new Set(["modified-transaction", "generated-transaction"]);

/** A tag a person wrote: not a hidden `_name` twin, not one `--auto` or the forecast stamps at read time. */
export function isCardTag(name: string): boolean {
    return !name.startsWith("_") && !MACHINE_TAGS.has(name);
}

/**
 * The engine's reading of one comma segment (`parse.rs tag_in_segment`): a
 * tag when any word precedes its first `:` — the last such word is the name.
 */
function isTagSegment(segment: string): boolean {
    const colon = segment.indexOf(":");
    return colon >= 0 && segment.slice(0, colon).trim() !== "";
}

/**
 * The names of the tags WRITTEN in a comment, by the same segment reading.
 * A posting's `tags` also holds what hledger inherits from its transaction
 * and its account (`type:` from an `account` directive); this tells the two apart.
 */
export function commentTagNames(comment: string): ReadonlySet<string> {
    const names = new Set<string>();
    for (const line of comment.split("\n")) {
        for (const segment of line.split(",")) {
            if (!isTagSegment(segment)) continue;
            const words = segment.slice(0, segment.indexOf(":")).trim().split(/\s+/);
            names.add(words[words.length - 1]);
        }
    }
    return names;
}

/** The free text of ONE comment line: its non-tag comma segments, trimmed, joined with `", "`. */
function lineFreeText(line: string): string {
    return line
        .trim()
        .split(",")
        .filter((segment) => !isTagSegment(segment))
        .map((segment) => segment.trim())
        .filter((segment) => segment !== "")
        .join(", ");
}

/**
 * The FREE TEXT of a transaction comment, one line per comment line that has
 * any: each line's non-tag comma segments, trimmed and rejoined with `", "`;
 * lines holding only tags (or nothing) are left out. Exactly what
 * `setTxnComment` reads and writes (`edit.rs comment_free_text`).
 */
export function commentFreeText(comment: string): string {
    return comment
        .split("\n")
        .map(lineFreeText)
        .filter((line) => line !== "")
        .join("\n");
}

/**
 * Free text as typed → the form `commentFreeText` gives it: each line's comma
 * segments trimmed and rejoined with `", "`, blank lines dropped. Tag-looking
 * text is kept, not filtered: the engine refuses it rather than this silently
 * dropping what the user typed.
 */
function normalizedFreeText(text: string): string {
    return text
        .split(/\r?\n/)
        .map((line) =>
            line
                .split(",")
                .map((segment) => segment.trim())
                .filter((segment) => segment !== "")
                .join(", ")
        )
        .filter((line) => line !== "")
        .join("\n");
}

/** The review card's form for `txn`: the header, free-text comment, tag chips, and the written postings. */
export function reviewFormOf(txn: Transaction): ReviewForm {
    return {
        date: txn.date,
        date2: txn.date2 ?? "",
        status: txn.status,
        code: txn.code,
        description: txn.description,
        comment: commentFreeText(txn.comment),
        tags: txn.tags.filter(([name]) => isCardTag(name)).map(([name, value]) => [name, value]),
        postings: txnToForm(txn).postings,
    };
}

/**
 * The comment a NEW transaction is written with, from the card's free
 * text and tag chips: the first free-text line, then every tag as
 * `name:value`, joined `", "` on the header's comment line; later free-text
 * lines follow, one per line. A checked Mark reviewed is a chip here, so the
 * stamp rides the one POST.
 */
export function addComment(form: ReviewForm): string {
    const [first = "", ...rest] = normalizedFreeText(form.comment).split("\n");
    const head = [first, ...form.tags.map(([name, value]) => `${name.trim()}:${value.trim()}`)].filter((part) => part !== "").join(", ");
    return [head, ...rest].join("\n").trim();
}

/** Two typed amounts denote the same number (`5.5` and `5.50` do; blank only equals blank). */
function sameAmount(a: string, b: string, mark: DecimalMark): boolean {
    const x = parseAmountInput(a, mark);
    const y = parseAmountInput(b, mark);
    if (x === null || y === null) return x === y && a.trim() === b.trim();
    const places = Math.max(x.p, y.p);
    return x.m * 10n ** BigInt(places - x.p) === y.m * 10n ** BigInt(places - y.p);
}

function sameJson(a: unknown, b: unknown): boolean {
    return JSON.stringify(a) === JSON.stringify(b);
}

/** A posting comment as the wire sends it: trailing whitespace off, `null` when blank. */
function postingComment(comment: string): string | null {
    return comment.trim() === "" ? null : comment.trimEnd();
}

/**
 * Whether `form` changes `original`'s postings in a way no surgical op can
 * write (a "split"): an amount, a commodity, a posting's status, type
 * or cost, an assertion other than removed, or a posting added or removed.
 * Such a save re-renders the transaction (`replace`), and is never applied to
 * similar transactions. An elided amount left blank is not a change, and
 * neither is an account, a posting comment or a removed assertion — each has
 * its own op.
 */
export function isSplit(original: Transaction, form: ReviewForm): boolean {
    const before = txnToForm(original).postings;
    if (before.length !== form.postings.length) return true;
    return before.some((was, at) => {
        const now = form.postings[at];
        return (
            now === undefined ||
            !sameAmount(was.amount, now.amount, markFor(was.commodity)) ||
            (parseAmountInput(now.amount) !== null && was.commodity.trim() !== now.commodity.trim()) ||
            was.status !== now.status ||
            was.type !== now.type ||
            !sameJson(was.cost, now.cost) ||
            !sameJson(was.lot ?? null, now.lot ?? null) ||
            (now.balanceAssertion !== null && !sameJson(was.balanceAssertion, now.balanceAssertion))
        );
    });
}

/** The first value of each tag name, in order. */
function firstValues(tags: readonly (readonly [string, string])[]): Map<string, string> {
    const values = new Map<string, string>();
    for (const [name, value] of tags) if (!values.has(name)) values.set(name, value);
    return values;
}

/** `setTxnTag` ops turning `before`'s tags into `after`'s: changed or added ones set, missing ones removed. */
function tagOps(before: readonly (readonly [string, string])[], after: readonly (readonly [string, string])[]): WireEditOp[] {
    const was = firstValues(before);
    const now = firstValues(after);
    const ops: WireEditOp[] = [];
    for (const [name, value] of now) if (was.get(name) !== value) ops.push({op: "setTxnTag", name, value});
    for (const name of was.keys()) if (!now.has(name)) ops.push({op: "setTxnTag", name, value: null});
    return ops;
}

/** The surgical header ops turning `original`'s header into `form`'s. */
function headerOps(original: Transaction, form: ReviewForm): WireEditOp[] {
    const ops: WireEditOp[] = [];
    const date = form.date.trim();
    if (date !== original.date) ops.push({op: "setDate", date});
    const date2 = form.date2.trim() === "" ? null : form.date2.trim();
    if (date2 !== (original.date2 ?? null)) ops.push({op: "setDate2", date2});
    if (form.status !== original.status) ops.push({op: "setStatus", status: form.status});
    const code = form.code.trim();
    if (code !== original.code) ops.push({op: "setCode", code: code === "" ? null : code});
    if (form.description.trim() !== original.description) ops.push({op: "setDescription", description: form.description.trim()});
    return ops;
}

/** The surgical posting ops turning `before`'s rows into `form`'s, row for row (no split). */
function postingOps(before: readonly PostingForm[], form: ReviewForm): WireEditOp[] {
    const ops: WireEditOp[] = [];
    form.postings.forEach((row, posting) => {
        const was = before[posting];
        if (was === undefined) return;
        const account = row.account.trim();
        if (account !== "" && account !== was.account) ops.push({op: "setPostingAccount", posting, account});
        const comment = postingComment(row.comment);
        if (comment !== postingComment(was.comment)) ops.push({op: "setPostingComment", posting, comment});
        if (was.balanceAssertion !== null && row.balanceAssertion === null) ops.push({op: "removePostingAssertion", posting});
    });
    return ops;
}

/**
 * The batch ops that save `form` over `original`, in the order the
 * engine wants them:
 *
 * - **No split:** one surgical op per changed field — `setDate`, `setDate2`,
 *   `setStatus`, `setCode`, `setDescription`, and per posting
 *   `setPostingAccount`, `setPostingComment` and `removePostingAssertion` —
 *   so the rest of the text (an elided amount, a hand-aligned column, a
 *   comment's spacing) is untouched.
 * - **A split** (`isSplit`: an amount, a commodity, a posting added or
 *   removed): `replace` first, re-rendering the one transaction from the
 *   form's header and rows with its comment as it was. An elided leg left
 *   blank is written blank.
 * - **Then, either way,** `setTxnTag` for each tag chip changed, added or
 *   removed, and `setTxnComment` when the free text changed — surgical over
 *   whichever text the ops before left.
 *
 * Empty when nothing changed. Positions are the form's rows: the postings the
 * file writes.
 */
export function formToOps(original: Transaction, form: ReviewForm, defaultCommodity = "$"): WireEditOp[] {
    const before = reviewFormOf(original);
    const ops: WireEditOp[] = [];
    if (isSplit(original, form)) {
        const body = formToBody(
            {
                date: form.date,
                date2: form.date2,
                status: form.status,
                code: form.code,
                description: form.description,
                comment: original.comment,
                postings: form.postings,
            },
            defaultCommodity
        );
        ops.push({op: "replace", transaction: body});
    } else {
        ops.push(...headerOps(original, form), ...postingOps(before.postings, form));
    }
    ops.push(...tagOps(before.tags, form.tags));
    const comment = normalizedFreeText(form.comment);
    if (comment !== before.comment) ops.push({op: "setTxnComment", comment});
    return ops;
}

/**
 * The ops a review save sends for its own card: `formToOps`, plus — when the
 * description changed — `payee-key:<original key>` so the rename can be
 * suggested once the raw text is gone, plus `reviewed:<date>` when the
 * card is being marked reviewed.
 */
export function cardOps(
    original: Transaction,
    form: ReviewForm,
    options: {key: string | null; reviewedOn: ISODate | null; defaultCommodity?: string}
): WireEditOp[] {
    const ops = formToOps(original, form, options.defaultCommodity);
    const renamed = form.description.trim() !== original.description;
    const hasKey = (tags: readonly (readonly [string, string])[]): boolean => tags.some(([name]) => name === PAYEE_KEY_TAG);
    if (renamed && options.key !== null && !hasKey(original.tags) && !hasKey(form.tags)) {
        ops.push({op: "setTxnTag", name: PAYEE_KEY_TAG, value: options.key});
    }
    if (options.reviewedOn !== null) ops.push({op: "setTxnTag", name: REVIEWED_TAG, value: options.reviewedOn});
    return ops;
}

/** What a card's save changes that may be applied to similar transactions. */
export interface CardChange {
    /** The new description, or null when it is unchanged. */
    description: string | null;
    /** Old account → new account, for each account the card moved. */
    accounts: ReadonlyMap<string, string>;
}

/**
 * What `form` changes over `original` that similar transactions could take:
 * the description and the accounts. Null for a split (never applied to
 * similar transactions) and when nothing applicable changed.
 */
export function cardChange(original: Transaction, form: ReviewForm): CardChange | null {
    if (isSplit(original, form)) return null;
    const before = txnToForm(original).postings;
    const accounts = new Map<string, string>();
    form.postings.forEach((row, at) => {
        const was = before[at]?.account;
        const now = row.account.trim();
        if (was !== undefined && now !== "" && now !== was && !accounts.has(was)) accounts.set(was, now);
    });
    const description = form.description.trim() !== original.description ? form.description.trim() : null;
    return description === null && accounts.size === 0 ? null : {description, accounts};
}

/**
 * The ops that apply `change` to one similar `candidate`: its description set,
 * and every WRITTEN posting on a moved account moved. Empty when nothing
 * applies (the candidate has none of the accounts and the description is
 * unchanged or already that). Never marks it reviewed.
 */
export function similarOps(candidate: Transaction, change: CardChange): WireEditOp[] {
    const ops: WireEditOp[] = [];
    if (change.description !== null && candidate.description !== change.description) ops.push({op: "setDescription", description: change.description});
    candidate.postings
        .filter((posting) => !isGeneratedPosting(posting))
        .forEach((posting, written) => {
            const account = change.accounts.get(posting.account);
            if (account !== undefined) ops.push({op: "setPostingAccount", posting: written, account});
        });
    return ops;
}
