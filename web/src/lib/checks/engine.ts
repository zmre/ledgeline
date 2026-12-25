// Problem types, the anchor key and the two groupings every consumer shares.
// Pure TS — no Svelte/DOM imports.
//
// The checks themselves run in the engine now: `/api/diagnostics`
// serves the engine diagnostics AND the five rules that used to live in
// `./rules.ts` (pending, uncategorized, negative-cash, missing-description,
// future-date), as of the browser's local date. See
// crates/ledgeline-core/src/view/checks.rs.

export type Severity = "error" | "warning" | "info";

/**
 * One finding, anchored to a transaction, an account, or neither (a finding
 * about a file line, whose location is in its message) — never both.
 *
 * `txnIndex` is hledger's 1-based transaction index (`tindex` in its JSON and the engine's).
 * It is null for a finding about an ACCOUNT — an `account` directive
 * (`account-tag`) or a running balance (`negative-cash`) — which has no one
 * transaction to point at, and for one about a FILE LINE (`strict-syntax`,
 * `csv-include`, `include-skipped`, `assert-rule`, `commodity-tag`), which has no account either:
 * its message starts `file:line:`. Consumers that jump to or flag a row must
 * treat null as "nothing to jump to" rather than as index 0.
 */
export interface Problem {
    txnIndex: number | null;
    /** The account, for an account-anchored finding; absent for a transaction's or a file line's. */
    account?: string;
    /** The anchored transaction's date and description, so a list needs no journal to draw it. */
    date?: string;
    description?: string;
    rule: string;
    severity: Severity;
    message: string;
    /** Present only in a list that includes hidden findings: why this one is hidden (a `problems:` tag, or the cutoff date). */
    hidden?: "tag" | "date";
}

/**
 * What a finding is about, as a string no two different anchors share: `t` and
 * the transaction index, `a` and the account, or `f` alone for a file line
 * (whose location is in the message, which every key built on this adds). The
 * prefix is what keeps an account named `7` or `null` from colliding with a
 * transaction or with a file finding.
 */
export function anchorKey(problem: Problem): string {
    if (problem.txnIndex !== null) return `t${problem.txnIndex}`;
    return problem.account === undefined ? "f" : `a${problem.account}`;
}

const SEVERITY_RANK: Record<Severity, number> = {info: 0, warning: 1, error: 2};

/** The most severe level present, or null when there are no problems. */
export function maxSeverity(problems: readonly Problem[]): Severity | null {
    let worst: Severity | null = null;
    for (const problem of problems) {
        if (worst === null || SEVERITY_RANK[problem.severity] > SEVERITY_RANK[worst]) worst = problem.severity;
        if (worst === "error") break;
    }
    return worst;
}

/**
 * Group problems by transaction index for O(1) row lookup.
 *
 * Unanchored problems are SKIPPED rather than collected under a placeholder key:
 * this map exists to decide which rows get a flag dot, and a finding about an
 * account or a file line belongs to no row. It is still in the full list, so
 * the drawer and the badge count it.
 */
export function groupByTxn(problems: readonly Problem[]): Map<number, Problem[]> {
    const byTxn = new Map<number, Problem[]>();
    for (const problem of problems) {
        if (problem.txnIndex === null) continue;
        const list = byTxn.get(problem.txnIndex);
        if (list === undefined) byTxn.set(problem.txnIndex, [problem]);
        else list.push(problem);
    }
    return byTxn;
}
