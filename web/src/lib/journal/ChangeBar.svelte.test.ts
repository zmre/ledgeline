// The bar that says what just changed, and `z`, against a fake engine that
// keeps changes the way the real one does.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {editing} from "#lib/stores/editing.svelte.js";
import {lastChange} from "#lib/stores/lastChange.svelte.js";
import {connectFakeEngine, FAKE_JOURNAL_INFO} from "#lib/testing/fakeEngine.js";
import ChangeBar from "./ChangeBar.svelte";
import {quickEdit} from "./quickEdit.svelte";
import {txnFixture} from "#lib/testing/reviewFixture.js";

let kept: {id: number; what: string}[] = [];
let undos: number[] = [];
let refusal: {status: number; message: string} | null = null;

async function press(key: string): Promise<void> {
    keymap.handle(new KeyboardEvent("keydown", {key, cancelable: true}));
    await tick();
}

const text = () => screen.queryByTestId("change-text")?.textContent;

beforeEach(async () => {
    kept = [
        {id: 12, what: "Deleted Corner Shop"},
        {id: 11, what: "Renamed to Bakery"},
    ];
    undos = [];
    refusal = null;
    await connectFakeEngine();
    vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) => {
        const path = new URL(String(input)).pathname;
        const json = (body: unknown, status = 200) => Promise.resolve(new Response(JSON.stringify(body), {status}));
        if (path.endsWith("/api/edit/undo")) {
            if (init?.method !== "POST") return json({changes: kept});
            if (refusal !== null) return Promise.resolve(new Response(refusal.message, {status: refusal.status}));
            const {id} = JSON.parse(String(init.body)) as {id: number};
            undos.push(id);
            const what = kept.find((change) => change.id === id)?.what;
            kept = kept.filter((change) => change.id !== id);
            return json({generation: "g2", what, index: 7, next: kept[0]});
        }
        if (path.endsWith("/api/transactions/3")) return json({deletedIndex: 3, remaining: 1, undo: kept[0]});
        if (path.endsWith("/api/transactions")) return Promise.resolve(new Response("", {status: 405}));
        if (path.endsWith("/api/journal")) return json(FAKE_JOURNAL_INFO);
        return json({count: 0, maxSeverity: null, diagnostics: []});
    });
    await editing.probe();
    lastChange.reset();
});
afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
    keymap.reset();
});

describe("COMPONENT ChangeBar", () => {
    it("says what a write did, and its button takes it back", async () => {
        render(ChangeBar);
        expect(text()).toBeUndefined();
        await editing.remove({index: 3, fingerprint: "fp-3"});
        await tick();
        expect(text()).toBe("Deleted Corner Shop");
        await fireEvent.click(screen.getByTestId("change-undo"));
        await vi.waitFor(() => expect(text()).toBe("Undone: Deleted Corner Shop"));
        expect(undos).toEqual([12]);
        expect(lastChange.restored?.txnIndex).toBe(7);
        expect(screen.getByTestId("change-undo").title).toBe("Renamed to Bakery");
    });

    it("steps aside while a row's fields are open, and is there again after", async () => {
        render(ChangeBar);
        await editing.remove({index: 3, fingerprint: "fp-3"});
        await tick();
        quickEdit.open({txn: txnFixture(5, "Rent"), half: false, focus: "description", description: true, account: null});
        await tick();
        expect(text()).toBeUndefined();
        quickEdit.cancel();
        await tick();
        expect(text()).toBe("Deleted Corner Shop");
    });

    it("undoes with z after the bar has gone, one change per press, until none are left", async () => {
        render(ChangeBar);
        await press("z");
        await press("z");
        await vi.waitFor(() => expect(undos).toEqual([12, 11]));
        await vi.waitFor(() => expect(text()).toBe("Undone: Renamed to Bakery"));
        expect(screen.queryByTestId("change-undo")).toBeNull();
        await press("z");
        await vi.waitFor(() => expect(text()).toBe("Nothing to undo"));
    });

    it("says why when the engine refuses, and never as if the journal page were at fault", async () => {
        refusal = {status: 409, message: "main.journal has changed since, so this can no longer be undone"};
        render(ChangeBar);
        await press("z");
        await vi.waitFor(() => expect(text()).toBe("Not undone: main.journal has changed since, so this can no longer be undone"));
        expect(editing.conflict).toBe(false);
    });

    it("goes by itself after eight seconds, but waits while the pointer is on it", async () => {
        vi.useFakeTimers();
        render(ChangeBar);
        lastChange.made({id: 1, what: "Added Bakery"});
        await tick();
        await vi.advanceTimersByTimeAsync(7000);
        expect(text()).toBe("Added Bakery");
        await fireEvent.pointerEnter(screen.getByTestId("change-bar"));
        await vi.advanceTimersByTimeAsync(60_000);
        expect(text()).toBe("Added Bakery");
        await fireEvent.pointerLeave(screen.getByTestId("change-bar"));
        await vi.advanceTimersByTimeAsync(8000);
        expect(text()).toBeUndefined();
    });

    it("never takes the focus", async () => {
        render(ChangeBar);
        const field = document.body.appendChild(document.createElement("input"));
        field.focus();
        lastChange.made({id: 1, what: "Added Bakery"});
        await tick();
        expect(document.activeElement).toBe(field);
        field.remove();
    });

    it("offers what may follow, by its key, for that change only", async () => {
        const run = vi.fn();
        const dismissed = vi.fn();
        render(ChangeBar);
        await press("R");
        lastChange.made({id: 1, what: "Category changed to Coffee"});
        lastChange.offer(2, {keys: "A", label: "Too late", run, dismissed});
        lastChange.offer(1, {keys: "R", label: "Always do this for Blue Bottle", run, dismissed});
        await tick();
        expect(screen.queryByText(/Too late/)).toBeNull();
        expect(screen.getByTestId("change-offer-R").textContent).toContain("Always do this for Blue Bottle");
        await press("R");
        expect(run).toHaveBeenCalledTimes(1);
        await fireEvent.click(screen.getByLabelText("Dismiss"));
        expect(dismissed).toHaveBeenCalledTimes(1);
        expect(text()).toBeUndefined();
        lastChange.made({id: 3, what: "Added Bakery"});
        await tick();
        expect(screen.queryByTestId("change-offer-R")).toBeNull();
    });
});
