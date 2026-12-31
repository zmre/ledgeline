// `GET`/`PATCH /api/ui-prefs` over the committed golden that
// crates/ledgeline-server/tests/native_wire_golden.rs replays byte for byte,
// so renaming a Rust key fails both suites at once.

import {readFileSync} from "node:fs";
import {describe, expect, it} from "vitest";
import {defaultUiPrefs, THEME_IDS} from "#lib/settings/uiPrefs.js";
import {ApiShapeError} from "./client";
import {decodeUiPrefsState} from "./nativeDecode";

function golden(name: string): Record<string, unknown> {
    return JSON.parse(readFileSync(new URL(`../../../../fixtures/native/v1/${name}.json`, import.meta.url), "utf8")) as Record<string, unknown>;
}

describe("UNIT nativeDecode — UI preferences over the ui-prefs golden", () => {
    it("decodes the built-in defaults, kept in the settings files, with no local keys and no issues", () => {
        const state = decodeUiPrefsState(golden("ui-prefs"));
        expect(state.prefs).toEqual(defaultUiPrefs());
        expect(state.storage).toBe("files");
        expect(state.localKeys).toEqual([]);
        expect(state.issues).toEqual([]);
    });

    it("decodes every theme id and a scale", () => {
        for (const theme of THEME_IDS) {
            const body = golden("ui-prefs");
            const state = decodeUiPrefsState({...body, prefs: {...(body.prefs as Record<string, unknown>), theme, uiScale: 175}});
            expect(state.prefs.theme).toBe(theme);
            expect(state.prefs.uiScale).toBe(175);
        }
    });

    it("decodes the update check's pref and skipped version, absent, null or empty as none", () => {
        const body = golden("ui-prefs");
        const withPrefs = (prefs: Record<string, unknown>) =>
            decodeUiPrefsState({...body, prefs: {...(body.prefs as Record<string, unknown>), ...prefs}}).prefs;
        expect(withPrefs({checkForUpdates: "on", skippedUpdateVersion: "0.5.0"})).toMatchObject({checkForUpdates: "on", skippedUpdateVersion: "0.5.0"});
        expect(withPrefs({checkForUpdates: "off", skippedUpdateVersion: ""})).toMatchObject({checkForUpdates: "off", skippedUpdateVersion: null});
        expect(withPrefs({skippedUpdateVersion: null})).toMatchObject({checkForUpdates: "ask", skippedUpdateVersion: null});
        expect(() => withPrefs({checkForUpdates: "yes"})).toThrow(ApiShapeError);
        expect(() => withPrefs({skippedUpdateVersion: 5})).toThrow(ApiShapeError);
    });

    it("decodes the external editor's switch and command, absent, null or empty as none", () => {
        const body = golden("ui-prefs");
        const withPrefs = (prefs: Record<string, unknown>) =>
            decodeUiPrefsState({...body, prefs: {...(body.prefs as Record<string, unknown>), ...prefs}}).prefs;
        expect(withPrefs({externalEditor: true, externalEditorCommand: "code -g {filename}:{linenum}"})).toMatchObject({
            externalEditor: true,
            externalEditorCommand: "code -g {filename}:{linenum}",
        });
        expect(withPrefs({externalEditorCommand: ""})).toMatchObject({externalEditor: false, externalEditorCommand: null});
        expect(withPrefs({externalEditorCommand: null})).toMatchObject({externalEditorCommand: null});
        // An engine from before the editor keys.
        const older = Object.fromEntries(Object.entries(body.prefs as Record<string, unknown>).filter(([key]) => !key.startsWith("externalEditor")));
        expect(decodeUiPrefsState({...body, prefs: older}).prefs).toMatchObject({externalEditor: false, externalEditorCommand: null});
        expect(() => withPrefs({externalEditor: "on"})).toThrow(ApiShapeError);
        expect(() => withPrefs({externalEditorCommand: 5})).toThrow(ApiShapeError);
    });

    it("decodes the keys the ledger's own file sets", () => {
        expect(decodeUiPrefsState({...golden("ui-prefs"), localKeys: ["columns.status", "matchWindow"]}).localKeys).toEqual(["columns.status", "matchWindow"]);
    });

    it("decodes issues, whole-file and per key", () => {
        const body = {
            ...golden("ui-prefs"),
            issues: [
                {file: "ledgeline.toml", key: null, message: "is not valid TOML"},
                {file: "ui-prefs.toml", key: "matchWindow", message: "must be a whole number"},
            ],
        };
        expect(decodeUiPrefsState(body).issues).toEqual([
            {file: "ledgeline.toml", key: null, message: "is not valid TOML"},
            {file: "ui-prefs.toml", key: "matchWindow", message: "must be a whole number"},
        ]);
    });

    it("decodes the journal layout keys, and defaults them from an older engine", () => {
        const body = golden("ui-prefs");
        const prefs = body.prefs as Record<string, unknown>;
        const set = decodeUiPrefsState({...body, prefs: {...prefs, journalRows: "compact", journalDetail: true, journalAmounts: "debitCredit"}}).prefs;
        expect(set).toMatchObject({journalRows: "compact", journalDetail: true, journalAmounts: "debitCredit"});
        const older = {...prefs};
        for (const key of ["journalRows", "journalDetail", "journalAmounts"]) delete older[key];
        expect(decodeUiPrefsState({...body, prefs: older}).prefs).toMatchObject({journalRows: "auto", journalDetail: false, journalAmounts: "signed"});
    });

    it("decodes the ticked exchange rates, and defaults them from an older engine", () => {
        const body = golden("ui-prefs");
        const prefs = body.prefs as Record<string, unknown>;
        expect(decodeUiPrefsState({...body, prefs: {...prefs, exchangeRates: ["€", "£"]}}).prefs.exchangeRates).toEqual(["€", "£"]);
        const older = {...prefs};
        delete older.exchangeRates;
        expect(decodeUiPrefsState({...body, prefs: older}).prefs.exchangeRates).toEqual([]);
        expect(() => decodeUiPrefsState({...body, prefs: {...prefs, exchangeRates: "€"}})).toThrow(ApiShapeError);
        expect(() => decodeUiPrefsState({...body, prefs: {...prefs, exchangeRates: [3]}})).toThrow(ApiShapeError);
    });

    it("decodes receivable matching, and defaults it from an older engine", () => {
        const body = golden("ui-prefs");
        const prefs = body.prefs as Record<string, unknown>;
        expect(decodeUiPrefsState({...body, prefs: {...prefs, receivableMatching: "links"}}).prefs.receivableMatching).toBe("links");
        const older = {...prefs};
        delete older.receivableMatching;
        expect(decodeUiPrefsState({...body, prefs: older}).prefs.receivableMatching).toBe("invoice-tag");
    });

    it("decodes each Reports tab's remembered Commodities choice, and defaults it from an older engine", () => {
        const body = golden("ui-prefs");
        const prefs = body.prefs as Record<string, unknown>;
        const reportCommodities = {
            ...defaultUiPrefs().reportCommodities,
            bs: {showIn: "₹", atCost: true, except: ["POINTS"]},
            is: {showIn: null, atCost: false, only: ["$", "€"]},
            holdings: {showIn: "€", atCost: false, except: []},
        };
        const decoded = decodeUiPrefsState({...body, prefs: {...prefs, reportCommodities}}).prefs.reportCommodities;
        expect(decoded).toEqual(reportCommodities);
        expect(Object.isFrozen(decoded.bs)).toBe(true);
        const older = {...prefs};
        delete older.reportCommodities;
        expect(decodeUiPrefsState({...body, prefs: older}).prefs.reportCommodities).toEqual(defaultUiPrefs().reportCommodities);
    });

    it("tells As recorded from nothing chosen on a tab that opens in the main money", () => {
        const body = golden("ui-prefs");
        const plain = {showIn: null, atCost: false, except: []};
        const prefs = body.prefs as {reportCommodities: Record<string, unknown>};
        const decode = (choices: Record<string, unknown>) =>
            decodeUiPrefsState({...body, prefs: {...prefs, reportCommodities: {...prefs.reportCommodities, ...choices}}}).prefs.reportCommodities;
        // Every view was saved like this whenever any was, so it is nobody's choice.
        const {bs, cf, nw} = decode({bs: plain, cf: {...plain, asRecorded: true}, nw: plain});
        expect(bs).toBeNull();
        expect(cf).toEqual(plain);
        expect(nw).toEqual(plain);
        // Anything else beside it says somebody was here.
        expect(decode({is: {...plain, atCost: true}}).is).toEqual({...plain, atCost: true});
    });

    describe("refuses a remembered Commodities choice it cannot read", () => {
        const choice = {showIn: null, atCost: false, except: []};
        const withChoices = (reportCommodities: unknown) => {
            const body = golden("ui-prefs");
            return {...body, prefs: {...(body.prefs as Record<string, unknown>), reportCommodities}};
        };
        it.each([
            ["not an object", withChoices([])],
            ["a missing tab", withChoices({bs: choice, is: choice})],
            ["a missing atCost", withChoices({bs: {showIn: null, except: []}, is: choice, accounts: choice})],
            ["an absent showIn", withChoices({bs: {atCost: false, except: []}, is: choice, accounts: choice})],
            ["both only and except", withChoices({bs: {...choice, only: ["$"]}, is: choice, accounts: choice})],
            ["neither only nor except", withChoices({bs: {showIn: null, atCost: false}, is: choice, accounts: choice})],
            ["a non-string commodity", withChoices({bs: {...choice, except: [3]}, is: choice, accounts: choice})],
        ])("%s", (_label, body) => {
            expect(() => decodeUiPrefsState(body)).toThrow(ApiShapeError);
        });
    });

    describe("refuses a body it cannot trust", () => {
        const withPrefs = (prefs: Record<string, unknown>) => {
            const body = golden("ui-prefs");
            return {...body, prefs: {...(body.prefs as Record<string, unknown>), ...prefs}};
        };
        const prefsWithout = (key: string) => {
            const body = golden("ui-prefs");
            const prefs = {...(body.prefs as Record<string, unknown>)};
            delete prefs[key];
            return {...body, prefs};
        };
        it.each([
            ["a missing key", prefsWithout("matchWindow")],
            ["a missing column", withPrefs({columns: {date: true}})],
            ["a mistyped flag", withPrefs({insightsOpen: "yes"})],
            ["an unknown tab", withPrefs({insightsTab: "gone"})],
            ["a fractional number", withPrefs({reviewMaxDays: 1.5})],
            ["an absent projection id", prefsWithout("lastProjectionId")],
            ["a non-array benchmark list", withPrefs({benchmarks: "SPY"})],
            ["an unknown theme", withPrefs({theme: "neon"})],
            ["an unknown journal row mode", withPrefs({journalRows: "detail"})],
            ["a mistyped journal detail flag", withPrefs({journalDetail: "yes"})],
            ["an unknown amounts style", withPrefs({journalAmounts: "drcr"})],
            ["an unknown receivable matching", withPrefs({receivableMatching: "newest"})],
            ["an absent theme", prefsWithout("theme")],
            ["a fractional scale", withPrefs({uiScale: 1.5})],
            ["a string scale", withPrefs({uiScale: "100"})],
            ["an unknown storage", {...golden("ui-prefs"), storage: "cloud"}],
            ["the retired ledger storage", {...golden("ui-prefs"), storage: "ledger"}],
            ["no localKeys array", {...golden("ui-prefs"), localKeys: undefined}],
            ["a non-string local key", {...golden("ui-prefs"), localKeys: [3]}],
            ["no issues array", {...golden("ui-prefs"), issues: null}],
            ["not an object", []],
        ])("%s", (_label, body) => {
            expect(() => decodeUiPrefsState(body)).toThrow(ApiShapeError);
        });
    });
});
