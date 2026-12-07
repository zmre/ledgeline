// The small wire decoders every engine-backed SPA's decode modules share: each
// checks one JSON value's shape and throws `ApiShapeError` naming where it was.
// Moved from Ledgeline's `journalViewDecode.ts` (which re-exports them) so the
// assistant (`#ui/assistant`) decodes with the same ones.

import type {Dec} from "#ui/money/dec.js";
import {ApiShapeError} from "./client";

export type Raw = Record<string, unknown>;

export function obj(raw: unknown, context: string): Raw {
    if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw new ApiShapeError(`${context}: expected an object`);
    return raw as Raw;
}

export function arr(raw: unknown, context: string): unknown[] {
    if (!Array.isArray(raw)) throw new ApiShapeError(`${context}: expected an array`);
    return raw;
}

export function str(raw: unknown, context: string): string {
    if (typeof raw !== "string") throw new ApiShapeError(`${context}: expected a string`);
    return raw;
}

export function num(raw: unknown, context: string): number {
    if (typeof raw !== "number" || !Number.isFinite(raw)) throw new ApiShapeError(`${context}: expected a number`);
    return raw;
}

export function bool(raw: unknown, context: string): boolean {
    if (typeof raw !== "boolean") throw new ApiShapeError(`${context}: expected a boolean`);
    return raw;
}

export function strings(raw: unknown, context: string): string[] {
    return Object.freeze(arr(raw, context).map((item, i) => str(item, `${context}[${i}]`))) as string[];
}

/** `{m, p}` → a frozen Dec. */
export function decodeViewDec(raw: unknown, context: string): Dec {
    const value = obj(raw, context);
    const m = str(value.m, `${context}.m`);
    if (!/^-?\d+$/.test(m)) throw new ApiShapeError(`${context}: mantissa ${JSON.stringify(m)} is not an integer`);
    const p = num(value.p, `${context}.p`);
    if (!Number.isSafeInteger(p) || p < 0) throw new ApiShapeError(`${context}: invalid places ${p}`);
    return Object.freeze({m: BigInt(m), p});
}
