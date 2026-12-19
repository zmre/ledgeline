// The journal's `E`: the cursored transaction in the user's own editor, by its
// tindex (the engine finds the file and line). Only while the editor is
// available and a row is cursored, so otherwise it neither fires nor shows on
// the `?` sheet. A separate file: the keymap and the journal view are module
// singletons.

import {render} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {editor, editorNotice} from "#lib/externalEditor/store.svelte.js";
import {editing} from "#lib/stores/editing.svelte.js";
import {journal} from "#lib/stores/journal.svelte.js";
import {journalView, resetJournalView} from "#lib/stores/journalView.svelte.js";
import {connectFakeEngine, FAKE_ENGINE, FAKE_JOURNAL_INFO} from "#lib/testing/fakeEngine.js";
import {summaryBody, VIEW_GENERATION, wireRow} from "#lib/testing/journalViewFixture.js";
import {transferHalf} from "#lib/testing/matchFixture.js";
import TransactionTable from "./TransactionTable.svelte";

const ROWS = [
    wireRow(transferHalf(41, "2026-11-02", "Whole Foods", "expenses:groceries", 8412)),
    wireRow(transferHalf(42, "2026-11-01", "Rent", "expenses:rent", 150000)),
];

let opens: unknown[] = [];
const embedded = window as {__LEDGELINE_EMBEDDED__?: boolean};

async function show(): Promise<void> {
    await connectFakeEngine();
    opens = [];
    vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) => {
        const path = new URL(String(input)).pathname;
        const json = (body: unknown, status = 200) => Promise.resolve(new Response(JSON.stringify(body), {status}));
        if (path.endsWith("/api/transactions")) return Promise.resolve(new Response("", {status: 405}));
        if (path.endsWith("/api/journal")) return json(FAKE_JOURNAL_INFO);
        if (path.endsWith("/api/diagnostics")) return json({count: 0, maxSeverity: null, diagnostics: []});
        if (path.endsWith("/api/journal/rows")) return json({generation: VIEW_GENERATION, total: ROWS.length, offset: 0, rows: ROWS});
        if (path.endsWith("/api/journal/summary")) return json(summaryBody(ROWS.length));
        if (path.endsWith("/api/external-editor/open")) {
            opens.push(JSON.parse(String(init?.body)));
            return json({file: "books.journal", line: 7});
        }
        return Promise.resolve(new Response(`no route for ${path}`, {status: 404}));
    });
    await editing.probe();
    await journal.refresh({force: true});
    resetJournalView();
    journalView.sync(FAKE_ENGINE, VIEW_GENERATION, {from: null, to: null, accounts: new Set(), query: ""});
    await vi.waitFor(() => {
        if (journalView.total === null || journalView.rowAt(0) === null) throw new Error("not loaded");
    });
}

async function press(key: string): Promise<void> {
    keymap.handle(new KeyboardEvent("keydown", {key, shiftKey: key === "E", cancelable: true}));
    await tick();
}

const listed = (): boolean => keymap.help.some((section) => section.rows.some((row) => row.keys === "E" && row.label === "Open in your editor"));

function available(on: boolean): void {
    editor.status = {supported: true, enabled: on, available: on, program: on ? "/usr/bin/nvim" : null, problem: null};
}

beforeEach(() => {
    embedded.__LEDGELINE_EMBEDDED__ = true;
    Object.defineProperty(HTMLElement.prototype, "clientWidth", {configurable: true, get: () => 1024});
});
afterEach(() => {
    Reflect.deleteProperty(embedded, "__LEDGELINE_EMBEDDED__");
    Reflect.deleteProperty(HTMLElement.prototype, "clientWidth");
    editor.status = null;
    editorNotice.dismiss();
    vi.unstubAllGlobals();
    keymap.reset();
});

describe("COMPONENT TransactionTable E", () => {
    it("opens the cursored transaction by its tindex, and says so", async () => {
        await show();
        available(true);
        render(TransactionTable);
        await press("j");
        await press("j");
        expect(listed()).toBe(true);
        await press("E");
        await vi.waitFor(() => expect(opens).toEqual([{transaction: 42}]));
        await vi.waitFor(() => expect(editorNotice.current?.text).toBe("Opened books.journal at line 7."));
    });

    it("neither fires nor shows with no row cursored", async () => {
        await show();
        available(true);
        render(TransactionTable);
        expect(listed()).toBe(false);
        await press("E");
        await tick();
        expect(opens).toEqual([]);
    });

    it("neither fires nor shows while the editor isn't available", async () => {
        await show();
        available(false);
        render(TransactionTable);
        await press("j");
        expect(listed()).toBe(false);
        await press("E");
        await tick();
        expect(opens).toEqual([]);
    });
});
