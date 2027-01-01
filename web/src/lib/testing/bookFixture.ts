// A whole-book export's preview, as the engine sends it: what the import
// screen's tests start from. Every payee and account here is invented.

/** One name of the file: a category the engine is sure of, unless `over` says otherwise. */
export function bookSource(name: string, over: Record<string, unknown> = {}): Record<string, unknown> {
    return {
        name,
        role: "category",
        kind: "expense",
        group: "sure",
        check: null,
        description: null,
        entries: 3,
        firstDate: "2024-02-03",
        lastDate: "2025-06-07",
        total: "42.50",
        account: `expenses:${name}`,
        answeredBy: null,
        statement: null,
        ...over,
    };
}

/** A name the engine asks about. */
export function bookCheck(name: string, message: string, over: Record<string, unknown> = {}): Record<string, unknown> {
    return bookSource(name, {group: "check", check: {reason: "name-suggests-other", message}, ...over});
}

/** A QuickBooks account that nothing maps and nothing suggests an account for. */
export function bookUnmapped(name: string): Record<string, unknown> {
    return bookSource(name, {
        role: null,
        kind: null,
        group: "check",
        check: {reason: "no-account", message: "Nothing in the file says which account this is."},
        account: null,
    });
}

/** Whether everything arrives: everything does, unless `over` says otherwise. */
export function bookArrival(over: Record<string, unknown> = {}): Record<string, unknown> {
    const tally = (count: number): Record<string, number> => ({inFile: count, inBooks: count, joined: 0, matched: 0, skipped: 0, missing: 0});
    return {
        transactions: tally(9),
        notes: tally(4),
        checkNumbers: tally(2),
        classes: tally(0),
        missing: [],
        missingTotal: 0,
        missingEarlier: 0,
        leftOut: [],
        balances: [],
        ...over,
    };
}

/** What entries imported before are missing of the file: one note, unless `over` says otherwise. */
export function bookFill(over: Record<string, unknown> = {}): Record<string, unknown> {
    return {
        entries: 1,
        notes: 1,
        checkNumbers: 0,
        classes: 0,
        tags: 0,
        kept: 0,
        notEditable: 0,
        accounts: 0,
        marked: 0,
        reconciled: [],
        reconciledNotes: [],
        ...over,
    };
}

export function bookPreview(stageId: string, over: Record<string, unknown> = {}): Record<string, unknown> {
    return {
        stageId,
        mode: "rename",
        defaultMode: "rename",
        canKeep: false,
        source: "qif",
        sourceLabel: "QIF",
        transactionCount: 9,
        postingCount: 18,
        dateFormat: {format: "%m/%d/%Y", ambiguous: false},
        unmappedAccounts: [],
        sample: [],
        idMatches: {new: 9, unchanged: 0, conflicting: [], conflictingTotal: 0},
        review: {all: 9, unknown: 0},
        problemCount: 0,
        problems: [],
        reconciled: [],
        reconciledNotes: [],
        sources: [],
        arrival: null,
        fill: null,
        similar: 0,
        refused: null,
        ...over,
    };
}

export function bookCommit(over: Record<string, unknown> = {}): Record<string, unknown> {
    return {
        imported: 9,
        updated: 0,
        idMatches: {new: 9, unchanged: 0, conflicting: [], conflictingTotal: 0},
        ordering: {inOrder: true, files: []},
        problemCount: 0,
        problems: [],
        reconciled: [],
        reconciledNotes: [],
        arrival: null,
        arrivalFailed: null,
        balances: [],
        filled: null,
        same: 0,
        leftOut: [],
        ...over,
    };
}

/** One request the fake engine was sent. */
export interface Asked {
    readonly method: string;
    readonly path: string;
    readonly body: Record<string, unknown>;
}

type Mapping = Record<string, {account?: string; kind?: string; type?: string}>;

const json = (body: unknown): Response => new Response(JSON.stringify(body), {status: 200, headers: {"Content-Type": "application/json"}});

/** Where the fake engine puts a name of a newly picked kind. */
const FAKE_PLACE: Readonly<Record<string, string>> = {
    income: "income",
    transfers: "equity:transfers",
    adjustment: "equity:adjustments",
    "other-asset": "assets",
};

/** `preview` as the engine answers it to `body`: with the mapping's accounts, and without the records a fix corrects. */
function answeredPreview(preview: Record<string, unknown>, body: Record<string, unknown>): Record<string, unknown> {
    const mapping = (body.mapping ?? {}) as Mapping;
    const sources = (preview.sources as Record<string, unknown>[]).map((source) => {
        const answer = mapping[source.name as string];
        if (answer === undefined) return source;
        const kind = answer.kind ?? source.kind;
        const account = answer.account ?? `${FAKE_PLACE[kind as string] ?? "expenses"}:${source.name as string}`;
        return {...source, kind, account, group: "sure", check: null, answeredBy: "mapping"};
    });
    const fixed = new Set(((body.fixes ?? []) as {id: string}[]).map((fix) => fix.id));
    const problems = (preview.problems as {id: string}[]).filter((problem) => !fixed.has(problem.id));
    const unmappedAccounts = sources.filter((source) => source.account === null).map((source) => source.name);
    return {
        ...preview,
        sources,
        problems,
        problemCount: (preview.problemCount as number) - ((preview.problems as unknown[]).length - problems.length),
        unmappedAccounts,
        ...(unmappedAccounts.length > 0 ? {idMatches: null, review: null} : {}),
    };
}

/**
 * A `fetch` that answers the whole-book import's routes the way the engine
 * does: the preview takes the answers so far. `held` can be changed under it,
 * for what the engine would say after the file was read again. `more` answers
 * any other route, by the end of its path.
 */
export function bookEngine(
    held: {preview: Record<string, unknown>; commit?: Record<string, unknown> | Response},
    more: Record<string, unknown> = {}
): {fetch: (url: string, init?: RequestInit) => Promise<Response>; asked: Asked[]} {
    const asked: Asked[] = [];
    const root = `/api/import/qb-journal/${held.preview.stageId as string}`;
    const answer = (url: string, init?: RequestInit): Response => {
        const path = (url.split("?", 1)[0] ?? url).replace(/^https?:\/\/[^/]+/, "");
        const method = init?.method ?? "GET";
        const body = typeof init?.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : {};
        asked.push({method, path: url.replace(/^https?:\/\/[^/]+/, ""), body});
        const key = Object.keys(more).find((route) => path.endsWith(route));
        const other = key === undefined ? undefined : more[key];
        if (other !== undefined) return other instanceof Response ? other.clone() : json(other);
        if (path === `${root}/preview`) return json(answeredPreview(held.preview, body));
        if (path === root && method === "PUT") return json({stageId: held.preview.stageId});
        if (path === `${root}/problems`) return json({problemCount: held.preview.problemCount, problems: held.preview.problems});
        if (path === "/api/import/qb-journal/commit") {
            const {commit} = held;
            return commit instanceof Response ? commit.clone() : json(commit ?? bookCommit());
        }
        return new Response(`no route for ${url}`, {status: 404});
    };
    return {fetch: (url, init) => Promise.resolve(answer(url, init)), asked};
}
