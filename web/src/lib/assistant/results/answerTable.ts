// A table the model typed into its answer, made into a result the user can
// chart (the answer's "Open in results"). Unlike every other result its
// figures were typed by the model, not computed from the books, so its
// provenance says so and it can't be saved as a report (a report reruns the
// steps that made it; this has none).
//
// Each column becomes a number column when every filled cell reads as one
// ("$1,234.56", "-1,234.56 EUR", "(12)", "12.5%"), a date column when every
// filled cell is a date, and text otherwise.

import {dec} from "#lib/domain/money.js";
import type {AmountCell, ColumnKind, DatasetCell, DatasetColumn, WireDataset} from "../types";

export const ANSWER_PROVENANCE = "the assistant's answer, as typed (not checked against your books)";

/** Cells that mean "nothing here". */
const EMPTY = new Set(["", "-", "—", "–", "n/a", "N/A"]);
const DATE = /^\d{4}-\d{2}(?:-\d{2})?$/;
/** Sign or "(" · commodity · sign · digits · commodity · ")". */
const NUMBER = /^(-|\()?\s*([^\d\s.,()+-]*)\s*(-)?\s*(\d[\d,]*(?:\.\d+)?|\.\d+)\s*([^\d\s.,()+-]*)\s*(\))?$/u;

/** A typed number as an exact amount, or `null` when it isn't one. */
export function parseTypedAmount(text: string): {commodity: string; mantissa: bigint; scale: number} | null {
    const match = NUMBER.exec(text.trim());
    if (match === null) return null;
    const [, lead, prefix, innerSign, digits, suffix, close] = match;
    if ((lead === "(") !== (close === ")")) return null;
    if (prefix !== "" && suffix !== "") return null;
    if (lead === "-" && innerSign === "-") return null;
    const plain = digits.replaceAll(",", "");
    const [whole, fraction = ""] = plain.split(".");
    const negative = lead !== undefined || innerSign !== undefined;
    const mantissa = BigInt(`${whole || "0"}${fraction}`);
    return {commodity: prefix || suffix, mantissa: negative ? -mantissa : mantissa, scale: fraction.length};
}

function columnKind(cells: readonly string[]): ColumnKind {
    const filled = cells.filter((cell) => !EMPTY.has(cell));
    if (filled.length === 0) return "text";
    if (filled.every((cell) => DATE.test(cell))) return "date";
    const numbers = filled.map(parseTypedAmount);
    if (numbers.some((n) => n === null)) return "text";
    return numbers.every((n) => n !== null && n.commodity === "" && n.scale === 0) ? "int" : "amount";
}

function cell(text: string, kind: ColumnKind): DatasetCell {
    if (EMPTY.has(text)) return null;
    if (kind === "int") return Number(parseTypedAmount(text)?.mantissa ?? 0);
    if (kind === "amount") {
        const n = parseTypedAmount(text);
        if (n === null) return text;
        const amount: AmountCell = {display: text, amounts: [{commodity: n.commodity, qty: dec(n.mantissa, n.scale)}]};
        return amount;
    }
    return text;
}

/** Unique, non-empty column names: charts pick columns by name. */
function columnNames(header: readonly string[]): string[] {
    const seen = new Set<string>();
    return header.map((raw, i) => {
        const base = raw.trim() || `Column ${i + 1}`;
        let name = base;
        for (let n = 2; seen.has(name); n += 1) name = `${base} (${n})`;
        seen.add(name);
        return name;
    });
}

/** The typed table as a dataset, every row loaded. */
export function answerTableDataset(id: string, title: string, header: readonly string[], rows: readonly (readonly string[])[]): WireDataset {
    const names = columnNames(header);
    const text = rows.map((row) => names.map((_, c) => (row[c] ?? "").trim()));
    const columns: DatasetColumn[] = names.map((name, c) => ({name, kind: columnKind(text.map((row) => row[c]))}));
    return {
        id,
        title,
        columns,
        total: text.length,
        offset: 0,
        rows: text.map((row) => row.map((value, c) => cell(value, columns[c].kind))),
        provenance: [ANSWER_PROVENANCE],
        command: null,
        truncated: false,
    };
}
