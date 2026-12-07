// Exact decimal money math (WP-02), the core every SPA shares. Non-negotiable:
// money is NEVER accumulated as floats. `Dec` is a scaled bigint built from
// hledger's decimalMantissa / decimalPlaces. Pure TS: no Svelte/DOM imports.
// Ledgeline's `domain/money.ts` re-exports this and adds display formatting.

/** Exact decimal: value = m / 10^p (mantissa, decimal places). */
export interface Dec {
    m: bigint;
    p: number;
}

export function dec(m: bigint | number, p: number): Dec {
    if (!Number.isInteger(p) || p < 0) {
        throw new RangeError(`dec: decimal places must be a non-negative integer, got ${p}`);
    }
    if (typeof m === "number") {
        if (!Number.isSafeInteger(m)) {
            throw new RangeError(`dec: mantissa ${m} is not a safe integer; construct from bigint instead`);
        }
        return {m: BigInt(m), p};
    }
    return {m, p};
}

const POW10: bigint[] = [1n];
export function pow10(n: number): bigint {
    while (POW10.length <= n) POW10.push(POW10[POW10.length - 1] * 10n);
    return POW10[n];
}

/** Exact rescale to a HIGHER-or-equal number of decimal places (never rounds). */
export function rescale(a: Dec, p: number): Dec {
    return a.p === p ? a : {m: a.m * pow10(p - a.p), p};
}

/** Exact addition: rescales the lower-p operand up; never rounds. */
export function add(a: Dec, b: Dec): Dec {
    const p = Math.max(a.p, b.p);
    return {m: rescale(a, p).m + rescale(b, p).m, p};
}

export function sub(a: Dec, b: Dec): Dec {
    return add(a, neg(b));
}

export function neg(a: Dec): Dec {
    return {m: -a.m, p: a.p};
}

/** Exact multiplication; result precision is a.p + b.p (price conversion only). */
export function mul(a: Dec, b: Dec): Dec {
    return {m: a.m * b.m, p: a.p + b.p};
}

export function cmp(a: Dec, b: Dec): -1 | 0 | 1 {
    const p = Math.max(a.p, b.p);
    const am = rescale(a, p).m;
    const bm = rescale(b, p).m;
    return am < bm ? -1 : am > bm ? 1 : 0;
}

export function isZero(a: Dec): boolean {
    return a.m === 0n;
}

/** DISPLAY ONLY (charts/export boundaries). Loses exactness by design. */
export function toNumber(a: Dec): number {
    return Number(a.m) / 10 ** a.p;
}
