// `GET`/`PATCH /api/ui-prefs` (plan 38 WP-5) over the committed golden that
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

    it("decodes the update check's pref and skipped version, absent, null or empty as none (plan 53)", () => {
        const body = golden("ui-prefs");
        const withPrefs = (prefs: Record<string, unknown>) =>
            decodeUiPrefsState({...body, prefs: {...(body.prefs as Record<string, unknown>), ...prefs}}).prefs;
        expect(withPrefs({checkForUpdates: "on", skippedUpdateVersion: "0.5.0"})).toMatchObject({checkForUpdates: "on", skippedUpdateVersion: "0.5.0"});
        expect(withPrefs({checkForUpdates: "off", skippedUpdateVersion: ""})).toMatchObject({checkForUpdates: "off", skippedUpdateVersion: null});
        expect(withPrefs({skippedUpdateVersion: null})).toMatchObject({checkForUpdates: "ask", skippedUpdateVersion: null});
        expect(() => withPrefs({checkForUpdates: "yes"})).toThrow(ApiShapeError);
        expect(() => withPrefs({skippedUpdateVersion: 5})).toThrow(ApiShapeError);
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
