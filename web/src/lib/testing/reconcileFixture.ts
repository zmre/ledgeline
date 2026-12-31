// Wire-shaped answers for the reconcile routes, for tests that drive the real
// stores and pages over a stubbed `fetch`. Invented data only.

export const cents = (value: number): {mantissa: string; places: number} => ({mantissa: String(value), places: 2});

export function affectedWire(overrides: Record<string, unknown> = {}): Record<string, unknown> {
    return {
        account: "assets:bank:checking",
        commodity: "$",
        date: "2026-03-31",
        statementOff: cents(-900),
        bookOff: cents(-900),
        removed: false,
        newest: true,
        ...overrides,
    };
}

export function accountWire(overrides: Record<string, unknown> = {}): Record<string, unknown> {
    return {
        account: "assets:bank:checking",
        commodity: "$",
        kind: "bank",
        owed: false,
        reconciled: {date: "2026-02-28", statement: cents(100000), state: "matches", off: null, index: 3},
        changed: false,
        entriesSince: 4,
        balance: cents(69000),
        lastEntry: "2026-04-02",
        draft: null,
        ...overrides,
    };
}

export function accountsWire(accounts: Record<string, unknown>[], overrides: Record<string, unknown> = {}): Record<string, unknown> {
    return {generation: "fake-1", canFinish: true, suggestedDate: "2026-03-31", accounts, ...overrides};
}

export function rowWire(id: string, date: string, description: string, amount: number, overrides: Record<string, unknown> = {}): Record<string, unknown> {
    return {
        id,
        index: 10,
        posting: 1,
        fingerprint: `fp-${id}`,
        date,
        description,
        code: "",
        account: "assets:bank:checking",
        others: ["expenses:food"],
        quantity: cents(amount),
        group: "current",
        ticked: false,
        status: "unmarked",
        fromBank: false,
        locked: null,
        ...overrides,
    };
}

export function sessionWire(rows: Record<string, unknown>[], overrides: Record<string, unknown> = {}): Record<string, unknown> {
    return {
        generation: "fake-1",
        account: "assets:bank:checking",
        commodity: "$",
        date: "2026-03-31",
        inclusive: false,
        owed: false,
        previous: {date: "2026-02-28", statement: cents(100000)},
        opening: cents(100000),
        statement: null,
        revision: "r1",
        adjustAgainst: "equity:balance adjustments",
        rows,
        draft: null,
        ...overrides,
    };
}

export function explainedWire(difference: number, overrides: Record<string, unknown> = {}): Record<string, unknown> {
    return {difference: cents(difference), explanations: [], partial: false, exact: null, revision: "r1", ...overrides};
}
