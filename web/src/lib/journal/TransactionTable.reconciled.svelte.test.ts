// What a reconciled entry looks like in the journal: the green circle in place
// of its mark, no "needs a look" stripe unless its category is unknown, no
// "Mark reviewed" in its sheet, and a quiet statement entry. A separate file:
// the keymap and the journal view are module singletons.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {minusDays} from "#lib/review/card.js";
import {editing} from "#lib/stores/editing.svelte.js";
import {localToday} from "#lib/stores/filters.svelte.js";
import {journalView, resetJournalView} from "#lib/stores/journalView.svelte.js";
import {connectFakeEngine, FAKE_ENGINE} from "#lib/testing/fakeEngine.js";
import {summaryBody, VIEW_GENERATION, wireRow} from "#lib/testing/journalViewFixture.js";
import {txnFixture} from "#lib/testing/reviewFixture.js";
import {keymap} from "#ui/keys/keymap.svelte.js";
import TransactionTable from "./TransactionTable.svelte";

const day = (ago: number) => minusDays(localToday(), ago);

const ROWS = [
    {...wireRow({...txnFixture(6, "Plain", "expenses:food", day(1)), status: "unmarked"}), reconciled: false},
    {...wireRow({...txnFixture(5, "Waiting", "expenses:food", day(2)), status: "pending"}), reconciled: false},
    {...wireRow({...txnFixture(4, "Seen by the bank", "expenses:food", day(3)), status: "cleared"}), reconciled: false},
    {...wireRow({...txnFixture(3, "On a statement", "expenses:food", day(4)), status: "cleared"}), reconciled: true},
    {...wireRow({...txnFixture(2, "Unknown but reconciled", "expenses:unknown", day(5)), status: "cleared"}), reconciled: true, unknown: true},
    {
        ...wireRow({
            ...txnFixture(1, "Statement balance", "assets:bank:checking", day(6)),
            status: "cleared",
            tags: [
                ["assert", ""],
                ["reconciled", day(6)],
                ["statement", "800.00"],
            ],
        }),
        reconciled: true,
    },
];

async function show(width: number): Promise<void> {
    Object.defineProperty(HTMLElement.prototype, "clientWidth", {configurable: true, get: () => width});
    await connectFakeEngine();
    vi.stubGlobal("fetch", (input: RequestInfo | URL) => {
        const url = new URL(String(input));
        const json = (body: unknown) => Promise.resolve(new Response(JSON.stringify(body), {status: 200}));
        if (url.pathname.endsWith("/api/transactions")) return Promise.resolve(new Response("", {status: 405}));
        if (url.pathname.endsWith("/api/journal/rows")) return json({generation: VIEW_GENERATION, total: ROWS.length, offset: 0, rows: ROWS});
        if (url.pathname.endsWith("/api/journal/summary")) return json(summaryBody(ROWS.length));
        return Promise.resolve(new Response("no route", {status: 404}));
    });
    await editing.probe();
    resetJournalView();
    journalView.sync(FAKE_ENGINE, VIEW_GENERATION, {from: null, to: null, accounts: new Set(), query: ""});
    await vi.waitFor(() => {
        if (journalView.summary === null || journalView.total === null) throw new Error("not loaded");
    });
    render(TransactionTable);
    await tick();
}

const row = (description: string): HTMLElement => {
    const found = screen.getAllByRole("row").find((candidate) => candidate.textContent?.includes(description));
    if (found === undefined) throw new Error(`no row ${description}`);
    return found;
};

afterEach(() => {
    vi.unstubAllGlobals();
    Reflect.deleteProperty(HTMLElement.prototype, "clientWidth");
    keymap.reset();
});

describe("COMPONENT TransactionTable reconciled entries", () => {
    it("draws each state as its own mark, and names it", async () => {
        await show(1024);
        const label = (description: string) => row(description).querySelector("[aria-label^='Cycle status']")?.getAttribute("aria-label");
        expect(label("Plain")).toBe("Cycle status (currently unmarked)");
        expect(label("Waiting")).toBe("Cycle status (currently pending)");
        expect(label("Seen by the bank")).toBe("Cycle status (currently cleared)");
        expect(label("On a statement")).toBe("Cycle status (currently reconciled)");
        expect(row("On a statement").querySelector("[data-status=reconciled] circle")).not.toBeNull();
        expect(row("Seen by the bank").querySelector("[data-status=cleared] rect")).not.toBeNull();
    });

    it("stripes a reconciled row only when its category is unknown", async () => {
        await show(1024);
        expect(row("Seen by the bank").dataset.reviewMarker).toBe("unreviewed");
        expect(row("On a statement").dataset.reviewMarker).toBeUndefined();
        expect(row("Unknown but reconciled").dataset.reviewMarker).toBe("unknown");
    });

    it("keeps the statement entry in the background", async () => {
        await show(1024);
        expect(row("Statement balance").className).toContain("text-muted");
        expect(row("On a statement").className).not.toContain("text-muted");
    });

    it("offers no Mark reviewed on a reconciled card", async () => {
        await show(390);
        const cards = await screen.findAllByTestId("journal-card");
        const buttons = () => [...screen.getByTestId("detail-actions").querySelectorAll("button")].map((button) => button.textContent?.trim());
        await fireEvent.click(cards[2]);
        expect(buttons()).toEqual(["Edit", "Mark reviewed"]);
        await fireEvent.keyDown(document.body, {key: "Escape"});
        await fireEvent.click(cards[3]);
        await tick();
        expect(buttons()).toEqual(["Edit"]);
        expect(screen.getByTestId("txn-detail").textContent).toContain("Reconciled");
    });
});
