// The Reports page's starting depth, from hledger.conf's `--depth`, mounted for
// real: which wins when the file arrives after a depth was picked is the
// page's own latch. In a file of its own because the config store keeps what it
// read, and this needs one that has read nothing yet.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {afterEach, expect, it, vi} from "vitest";
import {connectFakeEngine, journalInfoBody} from "#lib/testing/fakeEngine.js";
import {hledgerConfBody} from "#lib/testing/hledgerConfFixture.js";
import {journal} from "#lib/stores/journal.svelte.js";
import {hledgerConf} from "#lib/settings/hledgerConfStore.svelte.js";
import Page from "./+page.svelte";

vi.mock("$app/navigation", () => ({replaceState: vi.fn(), goto: vi.fn()}));

afterEach(() => {
    vi.unstubAllGlobals();
    window.history.replaceState(null, "", "/");
});

const NO_DEPTH = {all: null, perRegex: []};
const slider = (): HTMLInputElement => screen.getByLabelText<HTMLInputElement>("Account depth");
const openTab = (name: string): Promise<boolean> => fireEvent.click(screen.getByRole("tab", {name}));

it("keeps a depth picked before hledger.conf has loaded, and starts the other tabs at the file's", async () => {
    const deep = {type: "asset", typeDeclared: false, term: null, termGuessed: false};
    await connectFakeEngine({"/api/journal": journalInfoBody({accounts: {"assets:a:b:c:d:e": deep}})});
    const engine = globalThis.fetch;
    // The config file is slow: held until the depth has been picked.
    const waiting: (() => void)[] = [];
    let loaded = false;
    const conf = hledgerConfBody({
        effectiveDepth: {balancesheet: NO_DEPTH, incomestatement: {all: 5, perRegex: []}, cashflow: {all: 4, perRegex: []}, balance: {all: 1, perRegex: []}},
    });
    vi.stubGlobal("fetch", (url: string, init?: RequestInit) => {
        if (!url.endsWith("/api/hledger-conf")) return engine(url, init);
        const answer = (): Response => new Response(JSON.stringify(conf), {status: 200, headers: {"Content-Type": "application/json"}});
        return loaded ? Promise.resolve(answer()) : new Promise<Response>((resolve) => waiting.push(() => resolve(answer())));
    });

    window.history.replaceState(null, "", "/reports");
    render(Page);
    await vi.waitFor(() => expect(journal.accountNames).toHaveLength(1));
    await openTab("P&L");
    await fireEvent.input(slider(), {target: {value: "3"}});
    await openTab("Cash Flow");
    expect(slider().value).toBe("3");
    await fireEvent.input(slider(), {target: {value: "2"}});

    loaded = true;
    for (const release of waiting) release();
    await vi.waitFor(() => expect(hledgerConf.value).not.toBeNull());
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(slider().value).toBe("2");

    await openTab("P&L");
    expect(slider().value).toBe("3");

    // The other tabs had no depth picked on them: both are `hledger balance`.
    await openTab("Accounts");
    expect(slider().value).toBe("1");
    await fireEvent.input(slider(), {target: {value: "4"}});
    await openTab("Net Worth");
    expect(slider().value).toBe("1");
    // Picked since the file loaded, so coming back doesn't reset it.
    await fireEvent.input(slider(), {target: {value: "5"}});
    await openTab("Accounts");
    expect(slider().value).toBe("5");
});
