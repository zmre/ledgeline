// Lots: the per-lot holdings view's data, the lots status the
// one-time notice and the hledger 1.x warning read, and the pure helpers the
// lot editor uses to offer a sale's lots. Pure TS with relative imports only
// (holdings/purity.test.ts); the decoders are `api/lotsDecode.ts`.
//
// Hand-mirrored from `reports_api.rs` (`WireHoldingsLots`) and `lots_api.rs`
// (`WireLotsStatus`).

import {cmp, type Dec} from "../domain/money";
import type {ISODate} from "../domain/types";

/** One lot held on the report's date. */
export interface HeldLot {
    account: string;
    /** The lot subaccount hledger keeps it in, `assets:broker:{2026-01-15, $50}`. */
    lotAccount: string;
    commodity: string;
    date: ISODate;
    label: string | null;
    units: Dec;
    /** Per-unit cost basis, in `costCommodity`. */
    unitCost: Dec;
    costCommodity: string;
    /** `units × unitCost`. */
    cost: Dec;
    /** Gains realised so far from this lot, in `costCommodity`; null when none. */
    realised: Dec | null;
    /**
     * What `price`, `value`, `basis` and `unrealised` are in: the lot's
     * holding's row currency for the same Commodities choice on the Stocks tab.
     */
    currency: string;
    /** The commodity's price on the report's date, in `currency`. */
    price: {qty: Dec; date: ISODate; source: "directive" | "cost"} | null;
    value: Dec | null;
    /**
     * `cost` in `currency`: as written when the lot was bought in it, else
     * converted at the rate on the lot's date; null when there was no rate then.
     */
    basis: Dec | null;
    /** `value − basis`, when both are known. */
    unrealised: Dec | null;
}

/** Gains realised in one account, from one commodity. */
export interface RealisedGain {
    account: string;
    commodity: string;
    gain: Dec;
    gainCommodity: string;
}

/** `GET /api/holdings/lots`. */
export interface HoldingsLots {
    asOf: ISODate;
    base: string;
    lots: HeldLot[];
    realised: RealisedGain[];
}

/** One commodity a `lots:` tag tracks. */
export interface TrackedCommodity {
    commodity: string;
    method: string;
}

/** `GET /api/lots/status`. */
export interface LotsStatus {
    usesLots: boolean;
    tracked: TrackedCommodity[];
    /** The configured hledger, probed only for a book with lots; null otherwise or when none runs. */
    hledger: {version: string; readsLots: boolean} | null;
    editable: boolean;
    /** The reduction methods a `lots:` tag may name, hledger's spelling. */
    methods: string[];
}

/** The method a `lots:` tag tracks `commodity` by, or null when none does. */
export function trackedMethod(status: LotsStatus | null, commodity: string): string | null {
    return status?.tracked.find((tracked) => tracked.commodity === commodity)?.method ?? null;
}

/**
 * The hledger 1.x warning's text, or null when there is nothing to
 * warn about: the book uses lots and the configured hledger is 1.x, which
 * tracks none, so its reports and imports read the book differently.
 */
export function hledger1Warning(status: LotsStatus | null): string | null {
    if (status === null || !status.usesLots || status.hledger === null || status.hledger.readsLots) return null;
    return `This book uses lots, and the configured hledger (${status.hledger.version}) is 1.x, which reads lots differently: its own reports won't match Ledgeline's. Imports still work: Ledgeline reads statements itself. For matching numbers, use hledger 2: remove hledgerPath from prefs.toml (or LEDGELINE_HLEDGER), or point it at an hledger 2 binary.`;
}

/** The day before `date` (ISO), for "the lots held when this entry was made". */
export function dayBefore(date: ISODate): ISODate {
    const [y, m, d] = date.split("-").map(Number);
    const at = new Date(Date.UTC(y, m - 1, d) - 86_400_000);
    return at.toISOString().slice(0, 10);
}

/** The lots a sale of `commodity` from `account` could name: that account's (or its subaccounts'), oldest first. */
export function saleCandidates(lots: readonly HeldLot[], account: string, commodity: string): HeldLot[] {
    return lots
        .filter((lot) => lot.commodity === commodity && (lot.account === account || lot.account.startsWith(`${account}:`)))
        .sort((a, b) => a.date.localeCompare(b.date) || (a.label ?? "").localeCompare(b.label ?? "") || cmp(a.unitCost, b.unitCost));
}

/** The realised gains in a stable order for the lots view's footer: by account, then commodity. */
export function sortedRealised(realised: readonly RealisedGain[]): RealisedGain[] {
    return [...realised].sort((a, b) => a.account.localeCompare(b.account) || a.commodity.localeCompare(b.commodity));
}
