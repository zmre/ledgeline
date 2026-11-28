// Literal dataset JSON (plan 49 WP5) as the engine sends it, for the results tests.

import type {AmountCell, WireDataset} from "../types";

/** The wire form of an amount cell: `{display, amounts: [{commodity, qty: {m, p}}]}`. */
export const wireAmount = (display: string, ...amounts: [commodity: string, m: string, p: number][]) => ({
    display,
    amounts: amounts.map(([commodity, m, p]) => ({commodity, qty: {m, p}})),
});

/** The decoded form of the same. */
export const amount = (display: string, ...amounts: [commodity: string, m: bigint, p: number][]): AmountCell => ({
    display,
    amounts: amounts.map(([commodity, m, p]) => ({commodity, qty: {m, p}})),
});

export function wireDataset(overrides: Record<string, unknown> = {}): Record<string, unknown> {
    return {
        id: "d3",
        title: "Card spending by payee",
        columns: [
            {name: "payee", kind: "text"},
            {name: "date", kind: "date"},
            {name: "total", kind: "amount"},
            {name: "count", kind: "int"},
        ],
        total: 3,
        offset: 0,
        rows: [
            ["Grocer", "2026-01-05", wireAmount("$1,234.50", ["$", "123450", 2]), 12],
            ["Cafe", "2026-01-07", wireAmount("$45.10", ["$", "4510", 2]), 3],
            ["Refund", null, wireAmount("-$20.00", ["$", "-2000", 2]), 1],
        ],
        provenance: ["hledger register liabilities:card -O json", "group by payee", "top 10"],
        command: "hledger register liabilities:card",
        truncated: false,
        ...overrides,
    };
}

/** The decoded `wireDataset()`. */
export function dataset(overrides: Partial<WireDataset> = {}): WireDataset {
    return {
        id: "d3",
        title: "Card spending by payee",
        columns: [
            {name: "payee", kind: "text"},
            {name: "date", kind: "date"},
            {name: "total", kind: "amount"},
            {name: "count", kind: "int"},
        ],
        total: 3,
        offset: 0,
        rows: [
            ["Grocer", "2026-01-05", amount("$1,234.50", ["$", 123450n, 2]), 12],
            ["Cafe", "2026-01-07", amount("$45.10", ["$", 4510n, 2]), 3],
            ["Refund", null, amount("-$20.00", ["$", -2000n, 2]), 1],
        ],
        provenance: ["hledger register liabilities:card -O json", "group by payee", "top 10"],
        command: "hledger register liabilities:card",
        truncated: false,
        ...overrides,
    };
}
