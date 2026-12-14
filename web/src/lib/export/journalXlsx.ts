// Journal-tab xlsx export: the filtered transactions as an accountant-ready
// double-entry journal, laid out like QuickBooks Online's Journal report so it
// reads like what accountants already receive (and so our own QuickBooks
// journal importer, crates/ledgeline-core/src/qb_journal.rs, reads it back):
//
//   rows 1-3  title band: journal name, "Journal", date range; row 4 blank
//   row 5     header; column A is the unlabelled group-marker column
//   groups    `612` alone in column A, one row per posting (date and type
//             repeated on every row), then `Total for 612` with the group's
//             debit and credit totals
//   end       a `TOTAL` row, then a generation-timestamp footer
//
// The marker is the transaction's `id:` tag when it has exactly one and no other
// exported transaction shares it (a bank sync's or an earlier import's id),
// otherwise its transaction number (hledger's tindex). The QuickBooks importer
// writes the marker back as `id:`, so re-importing a file exported from a
// journal whose transactions carry ids finds them already there. A tindex is
// only a position in the journal and shifts when transactions are added, so
// it identifies nothing across exports (`markerOf`).
//
// A transaction with more than two accounts is simply a longer group — that is
// the point of the layout. With a running balance pinned, each
// group's `Total for` row also carries the pinned account's Change and Balance
// in two extra columns, and the date-range line names the account: export is
// "exactly what the table shows", and the table shows them. The headers avoid
// every word the QuickBooks importer keys on, so the file still reads back. Amounts are signed the hledger way, so
// `debit = amount > 0`, `credit = -amount` needs no account types.
//
// Loaded with `await import(...)` from the journal route ONLY, so neither this
// module nor exceljs reaches the journal tab's initial bundle.

import {add, neg, roundTo, displayPlaces, MAX_QUANTITY_DECIMALS, formatAmount, toNumber, type Dec} from "#lib/domain/money.js";
import type {AmountStyle, Posting, Transaction} from "#lib/domain/types.js";
import type {RunningCell} from "#lib/journalView/types.js";
import type {Workbook, Worksheet} from "exceljs"; // type-only: erased at build time
import {rowValue} from "#lib/format/rowValue.js";
import {downloadWorkbook, numberFormat} from "./xlsx";

/** QuickBooks has no notion of hledger's transaction kinds; every entry is a journal entry. */
const TRANSACTION_TYPE = "Journal Entry";

/** The QuickBooks dimension columns, emitted only when some exported entry carries the tag. */
const DIMENSIONS = [
    {tag: "class", header: "Item class"},
    {tag: "customer", header: "Customer full name"},
    {tag: "vendor", header: "Vendor"},
] as const;

export interface JournalExportMeta {
    /** The journal's display name (company line of the title band); null falls back to "Ledgeline". */
    title: string | null;
    /** Human date range, e.g. "2026-01-01 – 2026-12-31" or "all dates". */
    period: string;
    /** Generation time for the footer; injectable so tests are deterministic. */
    generatedAt?: Date;
    /** The pinned running balance, when there is one: the account, and each exported transaction's cell by tindex. */
    running?: {account: string; byIndex: ReadonlyMap<number, RunningCell>};
}

/**
 * Round to what the commodity displays at — its (declared) style precision,
 * under the non-money cap so a share count is never rounded to cents. Totals
 * are summed from these rounded values, so a `Total for` row always equals the
 * cells above it, in Excel as on paper.
 */
function shown(value: Dec, style: AmountStyle): Dec {
    return roundTo(value, displayPlaces(value, style.precision, MAX_QUANTITY_DECIMALS));
}

/** A posting's account as hledger writes it: `(a)` unbalanced virtual, `[a]` balanced virtual. */
function accountLabel(posting: Posting): string {
    if (posting.type === "virtual") return `(${posting.account})`;
    if (posting.type === "balancedVirtual") return `[${posting.account}]`;
    return posting.account;
}

function tagValue(posting: Posting, txn: Transaction, tag: string): string {
    const found = posting.tags.find(([name]) => name === tag) ?? txn.tags.find(([name]) => name === tag);
    return found?.[1] ?? "";
}

export interface JournalRow {
    date: string;
    num: string;
    name: string;
    description: string;
    account: string;
    commodity: string;
    /** Exactly one of debit/credit is set, both unsigned and already rounded to display. */
    debit: Dec | null;
    credit: Dec | null;
    quantity: string;
    dimensions: string[];
}

export interface JournalGroup {
    /** The transaction's tindex: what a running-balance cell is keyed on. */
    index: number;
    /** Column A's group marker (`markerOf`). */
    marker: string;
    rows: JournalRow[];
}

/** The transaction's `id:` tag values (header tags only). */
function idTags(txn: Transaction): string[] {
    return txn.tags.filter(([name]) => name === "id").map(([, value]) => value.trim());
}

/**
 * Each transaction's group marker: its one `id:` value when it has exactly
 * one, non-empty, that no other transaction in `txns` carries (as an id or as
 * a tindex marker), and that the importer could not mistake for its own rows
 * (`TOTAL`, or text starting `Total for `). Otherwise its tindex, which is
 * unique among the rest. Two ids on one transaction (a sync that added a
 * second) or one id on two transactions name no single transaction.
 */
export function markerOf(txns: readonly Transaction[]): Map<number, string> {
    const idCount = new Map<string, number>();
    for (const txn of txns) for (const id of new Set(idTags(txn))) idCount.set(id, (idCount.get(id) ?? 0) + 1);
    const candidate = (txn: Transaction): string | null => {
        const ids = idTags(txn);
        if (ids.length !== 1) return null;
        const [id] = ids;
        if (id === "" || idCount.get(id) !== 1 || id === "TOTAL" || id.startsWith("Total for ")) return null;
        return id;
    };
    const chosen = new Map(txns.map((txn) => [txn.index, candidate(txn)] as const));
    // An id equal to another transaction's tindex marker would open two groups
    // with one marker: that id falls back too, and its tindex may clash with
    // another id in turn, so repeat until nothing clashes. Ids are unique among
    // ids and tindexes among tindexes, so only the two kinds can meet.
    for (;;) {
        const numbers = new Set(txns.filter((txn) => chosen.get(txn.index) === null).map((txn) => String(txn.index)));
        const clashing = txns.filter((txn) => {
            const id = chosen.get(txn.index) ?? null;
            return id !== null && numbers.has(id);
        });
        if (clashing.length === 0) break;
        for (const txn of clashing) chosen.set(txn.index, null);
    }
    return new Map(txns.map((txn) => [txn.index, chosen.get(txn.index) ?? String(txn.index)] as const));
}

/**
 * The workbook's content, independent of exceljs: one group per transaction,
 * one row per posting amount (a multi-commodity posting gets a row each).
 */
export function journalGroups(txns: readonly Transaction[], styleOf: (commodity: string) => AmountStyle): JournalGroup[] {
    const markers = markerOf(txns);
    return txns.map((txn) => ({
        index: txn.index,
        marker: markers.get(txn.index) ?? String(txn.index),
        rows: txn.postings.flatMap((posting) =>
            posting.amounts.map((amount) => {
                const value = rowValue(amount, styleOf);
                const qty = shown(value.qty, styleOf(value.commodity));
                const negative = qty.m < 0n;
                return {
                    date: posting.date ?? txn.date,
                    num: txn.code,
                    name: txn.description,
                    description: posting.comment.trim() || txn.comment.trim(),
                    account: accountLabel(posting),
                    commodity: value.commodity,
                    debit: negative ? null : qty,
                    credit: negative ? neg(qty) : null,
                    quantity: value.quantity ?? "",
                    dimensions: DIMENSIONS.map(({tag}) => tagValue(posting, txn, tag)),
                };
            })
        ),
    }));
}

type Totals = Map<string, {debit: Dec; credit: Dec}>;

function addTotals(totals: Totals, rows: readonly JournalRow[]): Totals {
    for (const row of rows) {
        const prev = totals.get(row.commodity);
        const zero = {m: 0n, p: 0};
        totals.set(row.commodity, {
            debit: add(prev?.debit ?? zero, row.debit ?? zero),
            credit: add(prev?.credit ?? zero, row.credit ?? zero),
        });
    }
    return totals;
}

type Cell = ReturnType<Worksheet["getCell"]>;

function setMoney(cell: Cell, commodity: string, qty: Dec): void {
    cell.value = toNumber(qty);
    cell.numFmt = numberFormat(commodity, qty.p, qty.p);
    cell.alignment = {horizontal: "right"};
}

/** A totals cell: a real number for one commodity, `1,500.00 $, 10 AAPL`-style text for several. */
function setTotal(cell: Cell, totals: Totals, side: "debit" | "credit", styleOf: (commodity: string) => AmountStyle): void {
    const entries = [...totals.entries()].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
    if (entries.length === 1) {
        setMoney(cell, entries[0][0], entries[0][1][side]);
    } else {
        cell.value = entries.map(([commodity, t]) => formatAmount({commodity, qty: t[side], style: styleOf(commodity)}, MAX_QUANTITY_DECIMALS)).join(", ");
        cell.alignment = {horizontal: "right"};
    }
    cell.font = {bold: true};
}

/** Build the workbook (exported separately so tests can read it back without a DOM). */
export async function buildJournalWorkbook(
    txns: readonly Transaction[],
    styleOf: (commodity: string) => AmountStyle,
    meta: JournalExportMeta
): Promise<Workbook> {
    const {Workbook: ExcelWorkbook} = await import("exceljs");
    const workbook = new ExcelWorkbook();
    const ws = workbook.addWorksheet("Journal");
    const groups = journalGroups(txns, styleOf);
    const rows = groups.flatMap((group) => group.rows);
    const dimensions = DIMENSIONS.filter((_, i) => rows.some((row) => row.dimensions[i] !== ""));
    const withQuantity = rows.some((row) => row.quantity !== "");
    const running = meta.running;
    const runningCommodity = running === undefined ? null : ([...running.byIndex.values()][0]?.balance.commodity ?? null);

    const headers = [
        "",
        "Transaction date",
        "Transaction type",
        "Num",
        "Name",
        "Description",
        "Account Name",
        "Debit",
        "Credit",
        ...(running !== undefined ? ["Change", "Balance"] : []),
        ...(withQuantity ? ["Quantity"] : []),
        ...dimensions.map((d) => d.header),
    ];
    const col = (header: string): number => headers.indexOf(header) + 1;
    const DEBIT = col("Debit");
    const CREDIT = col("Credit");

    const lastCol = headers.length;
    const period =
        running === undefined
            ? meta.period
            : `${meta.period} · running balance of ${running.account}${runningCommodity === null ? "" : ` in ${runningCommodity}`}`;
    [meta.title ?? "Ledgeline", "Journal", period].forEach((text, i) => {
        ws.mergeCells(i + 1, 1, i + 1, lastCol);
        const cell = ws.getCell(i + 1, 1);
        cell.value = text;
        cell.alignment = {horizontal: "center"};
        cell.font = {bold: i < 2, size: i === 0 ? 14 : 11};
    });
    headers.forEach((header, i) => {
        const cell = ws.getCell(5, i + 1);
        if (header !== "") cell.value = header; // the marker column has no label at all
        cell.font = {bold: true};
        cell.border = {bottom: {style: "thin"}};
    });

    const styleColumn = (header: string, width: number): void => {
        if (col(header) > 0) ws.getColumn(col(header)).width = width;
    };
    ws.getColumn(1).width = 12;
    styleColumn("Transaction date", 14);
    styleColumn("Transaction type", 14);
    styleColumn("Num", 8);
    styleColumn("Name", 32);
    styleColumn("Description", 32);
    styleColumn("Account Name", 36);
    styleColumn("Debit", 14);
    styleColumn("Credit", 14);
    styleColumn("Change", 14);
    styleColumn("Balance", 16);
    styleColumn("Quantity", 28);
    for (const d of dimensions) styleColumn(d.header, 20);
    ws.views = [{state: "frozen", ySplit: 5}];

    let rowIx = 6;
    const grand: Totals = new Map();
    for (const group of groups) {
        ws.getCell(rowIx, 1).value = group.marker;
        rowIx += 1;
        const first = rowIx;
        for (const row of group.rows) {
            const [y, m, d] = row.date.split("-").map(Number);
            const date = ws.getCell(rowIx, col("Transaction date"));
            date.value = new Date(Date.UTC(y, m - 1, d));
            date.numFmt = "mm/dd/yyyy";
            ws.getCell(rowIx, col("Transaction type")).value = TRANSACTION_TYPE;
            if (row.num !== "") ws.getCell(rowIx, col("Num")).value = row.num;
            ws.getCell(rowIx, col("Name")).value = row.name;
            if (row.description !== "") ws.getCell(rowIx, col("Description")).value = row.description;
            ws.getCell(rowIx, col("Account Name")).value = row.account;
            if (row.debit !== null) setMoney(ws.getCell(rowIx, DEBIT), row.commodity, row.debit);
            if (row.credit !== null) setMoney(ws.getCell(rowIx, CREDIT), row.commodity, row.credit);
            if (row.quantity !== "") ws.getCell(rowIx, col("Quantity")).value = row.quantity;
            dimensions.forEach((dimension) => {
                const value = row.dimensions[DIMENSIONS.indexOf(dimension)];
                if (value !== "") ws.getCell(rowIx, col(dimension.header)).value = value;
            });
            rowIx += 1;
        }
        const totals = addTotals(new Map(), group.rows);
        addTotals(grand, group.rows);
        const marker = ws.getCell(rowIx, 1);
        marker.value = `Total for ${group.marker}`;
        marker.font = {bold: true};
        setTotal(ws.getCell(rowIx, DEBIT), totals, "debit", styleOf);
        setTotal(ws.getCell(rowIx, CREDIT), totals, "credit", styleOf);
        const cell = running?.byIndex.get(group.index);
        if (cell !== undefined) {
            if (cell.change !== null) setMoney(ws.getCell(rowIx, col("Change")), cell.change.commodity, shown(cell.change.qty, cell.change.style));
            setMoney(ws.getCell(rowIx, col("Balance")), cell.balance.commodity, shown(cell.balance.qty, cell.balance.style));
        }
        // Like QuickBooks, a single-commodity total is a live SUM over its rows
        // (with the value cached beside it), so an accountant's edit re-totals.
        if (totals.size === 1 && rowIx > first) {
            for (const [column, side] of [
                [DEBIT, "debit"],
                [CREDIT, "credit"],
            ] as const) {
                const cell = ws.getCell(rowIx, column);
                const letter = ws.getColumn(column).letter;
                cell.value = {formula: `SUM(${letter}${first}:${letter}${rowIx - 1})`, result: toNumber([...totals.values()][0][side])};
            }
        }
        rowIx += 1;
    }

    const total = ws.getCell(rowIx, 1);
    total.value = "TOTAL";
    total.font = {bold: true};
    if (grand.size > 0) {
        setTotal(ws.getCell(rowIx, DEBIT), grand, "debit", styleOf);
        setTotal(ws.getCell(rowIx, CREDIT), grand, "credit", styleOf);
    }
    rowIx += 2;
    const generatedAt = meta.generatedAt ?? new Date();
    ws.getCell(rowIx, 1).value = `Generated by Ledgeline ${generatedAt.toLocaleString()}`;
    ws.getCell(rowIx, 1).font = {italic: true, size: 9, color: {argb: "FF64748B"}};
    return workbook;
}

/** Build the journal .xlsx and trigger a browser download. */
export async function exportJournalXlsx(
    txns: readonly Transaction[],
    styleOf: (commodity: string) => AmountStyle,
    meta: JournalExportMeta,
    filename: string
): Promise<void> {
    await downloadWorkbook(await buildJournalWorkbook(txns, styleOf, meta), filename);
}
