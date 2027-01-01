// Starting from another app opens new books under the page, at the same
// address and often under the same file name, so nothing but the wizard can say
// that they are other books. What was the old books' must go: their filter, and
// the choices they remember.

import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {unchosenChoices} from "#lib/reports/ui/params.js";
import {filters} from "#lib/stores/filters.svelte.js";
import {journal} from "#lib/stores/journal.svelte.js";
import {reportFilter} from "#lib/stores/reportFilter.svelte.js";
import {settings} from "#lib/stores/settings.svelte.js";
import {connectFakeEngine, FAKE_ENGINE, journalInfoBody, keepUiPrefsOnFakeEngine, routes, uiPrefsBody} from "#lib/testing/fakeEngine.js";
import {wizard} from "./wizardStore.svelte";

const offered = vi.hoisted(() => ({file: vi.fn(() => Promise.resolve())}));
vi.mock("#lib/imports/importStore.svelte.js", () => ({importStore: {reloadCapabilities: () => Promise.resolve(), offerFile: offered.file}}));

const EUROS = {showIn: "€", atCost: false, except: []};

beforeEach(() => connectFakeEngine());
afterEach(async () => {
    await reportFilter.apply("");
    filters.reset();
    vi.unstubAllGlobals();
});

describe("STORE wizard — starting from another app", () => {
    it("leaves the old books' filter and remembered choices behind, though the file has the same name", async () => {
        await keepUiPrefsOnFakeEngine({reportCommodities: {...unchosenChoices(), bs: EUROS}});
        const old = {"/api/journal": journalInfoBody({file: "main.journal", generation: "old"})};
        vi.stubGlobal("fetch", routes(old));
        await journal.refresh({force: true});
        await reportFilter.apply("acct:ira");
        filters.replace({from: "2025-01-01", to: "2025-12-31", accounts: new Set(["assets:ira"]), query: "rollover", preset: null, within: "acct:ira"});
        expect(settings.reportCommodities.bs).toEqual(EUROS);

        const saved: string[] = [];
        const answer = routes({
            "/api/journal": journalInfoBody({file: "main.journal", generation: "new"}),
            "/api/ui-prefs": uiPrefsBody(),
        });
        vi.stubGlobal("fetch", (url: string, init?: RequestInit) => {
            if (init?.method === "PATCH") saved.push(String(init.body));
            return answer(url);
        });
        const file = new File(["!Type:Bank"], "old.qif");
        wizard.chooseFile(file);
        await wizard.handOffToImport();

        expect(offered.file).toHaveBeenCalledExactlyOnceWith(file);
        expect({text: reportFilter.text, applied: reportFilter.applied}).toEqual({text: "", applied: ""});
        expect(filters.value).toMatchObject({accounts: new Set(), query: "", preset: "last90"});
        expect(filters.value.within ?? null).toBeNull();
        expect(settings.reportCommodities.bs).toBeNull();

        // The choice the old books had is news to these, so it is saved.
        settings.setReportCommodities("bs", EUROS);
        await settings.loadUiPrefs(FAKE_ENGINE);
        expect(saved.join()).toContain("€");
    });
});
