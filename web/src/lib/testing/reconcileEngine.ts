// A stubbed engine with the reconcile routes on it, for the store and the page.
// Its answers are plain data a test can change between requests, and `sent`
// holds every write in order.

import {vi} from "vitest";
import {journal} from "#lib/stores/journal.svelte.js";
import {connectFakeEngine, journalInfoBody} from "./fakeEngine";
import {accountsWire, cents, explainedWire} from "./reconcileFixture";

export interface Sent {
    method: string;
    path: string;
    query: string;
    body: Record<string, unknown>;
    /** Sent so as to outlive its page. */
    keepalive: boolean;
}

type Answer = Record<string, unknown>;

export interface ReconcileEngine {
    generation: string;
    accounts: Record<string, unknown>;
    /** What `session` answers, for the query it was asked with. */
    session: (query: URLSearchParams) => Answer | Promise<Answer>;
    explain: (body: Record<string, unknown>) => Answer;
    adjust: (body: Record<string, unknown>) => Answer;
    finish: (body: Record<string, unknown>) => Answer | Promise<Answer>;
    changed: Record<string, unknown>[];
    draft: () => Answer | Promise<Answer>;
    /** What a delete by number answers; the books have moved on once it has. */
    remove: () => Answer | Promise<Answer>;
    sent: Sent[];
    /** The writes to one route. */
    to(path: string): Sent[];
    /** Another program wrote to the books: the next poll sees it. */
    moveOn(generation: string): Promise<void>;
}

const UNDO = {id: 7, what: "Reconciled checking through Mar 31, 2026", index: 3};

export async function connectReconcileEngine(overrides: Partial<ReconcileEngine> = {}): Promise<ReconcileEngine> {
    const engine: ReconcileEngine = {
        generation: "fake-1",
        accounts: accountsWire([]),
        session: () => ({status: 404, message: "no session"}),
        explain: () => explainedWire(0),
        adjust: () => ({generation: "fake-2", undo: {id: 8, what: "Added Balance adjustment"}}),
        finish: (body) => ({
            generation: "fake-2",
            account: body.account,
            commodity: body.commodity,
            date: body.date,
            statement: body.statement ?? cents(0),
            ticked: (body.ticked as string[]).length,
            marked: 1,
            outstanding: 1,
            index: 3,
            undo: UNDO,
        }),
        changed: [],
        draft: () => ({}),
        remove: () => ({deletedIndex: 1, remaining: 1}),
        sent: [],
        to: (path) => engine.sent.filter((request) => request.path === path),
        moveOn: async (generation) => {
            engine.generation = generation;
            await journal.refresh({force: true});
        },
        ...overrides,
    };
    await connectFakeEngine();
    vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) => {
        const url = new URL(String(input));
        const method = init?.method ?? "GET";
        const body = (typeof init?.body === "string" ? JSON.parse(init.body) : {}) as Record<string, unknown>;
        const reply = (answer: Answer) =>
            Promise.resolve(
                typeof answer.status === "number" && typeof answer.message === "string"
                    ? new Response(answer.message, {status: answer.status})
                    : new Response(JSON.stringify(answer), {status: 200})
            );
        if (method !== "GET") engine.sent.push({method, path: url.pathname, query: url.search, body, keepalive: init?.keepalive === true});
        if (method === "DELETE" && url.pathname.startsWith("/api/transactions/"))
            return Promise.resolve(engine.remove()).then((answer) => {
                engine.generation = `${engine.generation}+`;
                return reply(answer);
            });
        switch (url.pathname) {
            case "/api/journal":
                return reply(journalInfoBody({generation: engine.generation, accounts: {}}));
            case "/api/diagnostics":
                return reply({count: 0, maxSeverity: null, diagnostics: []});
            case "/api/reconcile/accounts":
                return reply({...engine.accounts, generation: engine.generation});
            case "/api/reconcile/session":
                return Promise.resolve(engine.session(url.searchParams)).then((answer) => reply({...answer, generation: engine.generation}));
            case "/api/reconcile/explain":
                return reply(engine.explain(body));
            case "/api/reconcile/adjust":
            case "/api/reconcile/finish":
                return Promise.resolve(url.pathname.endsWith("adjust") ? engine.adjust(body) : engine.finish(body)).then((answer) => {
                    if (typeof answer.generation === "string") engine.generation = answer.generation;
                    return reply(answer);
                });
            case "/api/reconcile/changed":
                return reply({generation: engine.generation, periods: engine.changed});
            case "/api/reconcile/draft":
                return Promise.resolve(engine.draft()).then(reply);
            case "/api/edit/undo":
                engine.generation = "fake-3";
                return reply(method === "GET" ? {changes: [UNDO]} : {generation: engine.generation, what: UNDO.what, next: null});
            default:
                return Promise.resolve(new Response("no route", {status: 404}));
        }
    });
    await journal.refresh({force: true});
    return engine;
}
