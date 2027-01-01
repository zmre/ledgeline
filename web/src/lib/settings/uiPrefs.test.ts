// The pure half of the view-state move: reading an old
// localStorage blob, turning it into the one-time migration patch, and keeping
// pending saves to the keys that changed.

import {describe, expect, it} from "vitest";
import {
    applyPatch,
    cleanDismissed,
    cleanUiPrefs,
    defaultUiPrefs,
    isOptionalRelDir,
    isRelDir,
    isThemeId,
    legacyUiPatch,
    mergePatch,
    PINNABLE_UI_PREF_KEYS,
    THEME_IDS,
    UI_PREF_KEYS,
    UI_SCALE_DEFAULT,
    UI_SCALE_RANGE,
    withoutLocalKeys,
    withoutUiFields,
} from "./uiPrefs";

describe("UNIT uiPrefs", () => {
    it("keeps dismissed suggestions as the engine does: trimmed, deduplicated, no blanks or control characters", () => {
        expect(cleanDismissed([" S1 expenses:software ", "S1 expenses:software", "", "S4 a\u0001", 7, "S8 b"])).toEqual(["S1 expenses:software", "S8 b"]);
        expect(cleanDismissed("S1 a")).toEqual([]);
        expect(cleanDismissed([`S1 ${"x".repeat(300)}`])).toEqual([]);
        expect(cleanUiPrefs({}).dismissedSuggestions).toEqual([]);
    });

    it("names every view setting, and never the connection", () => {
        expect([...UI_PREF_KEYS].sort()).toEqual(Object.keys(defaultUiPrefs()).sort());
        expect(UI_PREF_KEYS).toHaveLength(52);
        expect(UI_PREF_KEYS).not.toContain("serverUrl");
        expect(UI_PREF_KEYS).not.toContain("serverToken");
    });

    it("cleans a stale blob the way the store always has", () => {
        const prefs = cleanUiPrefs({
            columns: {date: false, amount: "no"},
            insightsTab: "gone",
            holdingsPieDimension: "sector",
            lastProjectionId: "",
            benchmarks: ["SPY", "spy", "SPY", 3],
            matchWindow: 0,
            matchLookback: 99999,
            reviewRecentLimit: "lots",
        });
        expect(prefs.columns).toEqual({date: false, status: true, description: true, accounts: true, amount: true});
        expect(prefs.insightsTab).toBe("activity");
        expect(prefs.holdingsPieDimension).toBe("sector");
        expect(prefs.lastProjectionId).toBeNull();
        expect(prefs.benchmarks).toEqual(["SPY"]);
        expect(prefs.matchWindow).toBe(1);
        expect(prefs.matchLookback).toBe(36500);
        expect(prefs.reviewRecentLimit).toBe(50);
    });

    it("lists the 22 theme ids once each, and defaults to the OS-following one at 100 %", () => {
        expect(THEME_IDS).toHaveLength(22);
        expect(new Set(THEME_IDS).size).toBe(22);
        expect(defaultUiPrefs().theme).toBe("default");
        expect(defaultUiPrefs().uiScale).toBe(100);
        expect(UI_SCALE_DEFAULT).toBe(100);
        expect(UI_SCALE_RANGE).toEqual([50, 300]);
        expect(PINNABLE_UI_PREF_KEYS).toEqual([
            "theme",
            "uiScale",
            "autoPrices",
            "autoPricesWeeks",
            "exchangeRates",
            "autoSync",
            "autoSyncEveryHours",
            "syncSourceDir",
            "syncKeepSourceDays",
            "manualRemindDays",
            "autoRecognize",
            "settlementLookbackDays",
            "settlementToleranceBps",
            "settlementLeadDays",
            "receivableMatching",
            "returnIncomeAccounts",
            "autoSortJournal",
            "importExplicitCosts",
            "reconcileMarksCleared",
            "journalRows",
            "journalAmounts",
            "journalAutoRunning",
        ]);
        expect(isThemeId("tokyo-night-day")).toBe(true);
        expect(isThemeId("Nord")).toBe(false);
        expect(isThemeId(undefined)).toBe(false);
    });

    it("defaults the update check to ask, with nothing skipped, and cleans hand edits", () => {
        expect(defaultUiPrefs()).toMatchObject({checkForUpdates: "ask", skippedUpdateVersion: null});
        expect(cleanUiPrefs({checkForUpdates: "on", skippedUpdateVersion: "0.5.0"})).toMatchObject({checkForUpdates: "on", skippedUpdateVersion: "0.5.0"});
        expect(cleanUiPrefs({checkForUpdates: true, skippedUpdateVersion: ""})).toMatchObject({checkForUpdates: "ask", skippedUpdateVersion: null});
        expect(cleanUiPrefs({checkForUpdates: "yes", skippedUpdateVersion: 5})).toMatchObject({checkForUpdates: "ask", skippedUpdateVersion: null});
    });

    it("defaults the external editor off with no command, and cleans hand edits", () => {
        expect(defaultUiPrefs()).toMatchObject({externalEditor: false, externalEditorCommand: null});
        expect(cleanUiPrefs({externalEditor: true, externalEditorCommand: "neovide {filename} +{linenum}"})).toMatchObject({
            externalEditor: true,
            externalEditorCommand: "neovide {filename} +{linenum}",
        });
        expect(cleanUiPrefs({externalEditor: "yes", externalEditorCommand: ""})).toMatchObject({externalEditor: false, externalEditorCommand: null});
        expect(cleanUiPrefs({externalEditorCommand: 5})).toMatchObject({externalEditorCommand: null});
    });

    it("never lets a ledger pin the external editor", () => {
        expect(PINNABLE_UI_PREF_KEYS).not.toContain("externalEditor");
        expect(PINNABLE_UI_PREF_KEYS).not.toContain("externalEditorCommand");
    });

    it("never lets a ledger pin the update check", () => {
        expect(PINNABLE_UI_PREF_KEYS).not.toContain("checkForUpdates");
        expect(PINNABLE_UI_PREF_KEYS).not.toContain("skippedUpdateVersion");
    });

    it("defaults automatic prices off with six weeks, and clamps a hand-edited week count", () => {
        expect(defaultUiPrefs()).toMatchObject({autoPrices: false, autoPricesWeeks: 6});
        expect(cleanUiPrefs({autoPrices: true, autoPricesWeeks: 99})).toMatchObject({autoPrices: true, autoPricesWeeks: 52});
        expect(cleanUiPrefs({autoPrices: "yes", autoPricesWeeks: -1})).toMatchObject({autoPrices: false, autoPricesWeeks: 0});
    });

    it("defaults recognition off, grouped, with a 180-day, 3% settlement matcher, and cleans hand edits", () => {
        expect(defaultUiPrefs()).toMatchObject({
            autoRecognize: false,
            recognitionRows: "group",
            settlementLookbackDays: 180,
            settlementToleranceBps: 300,
            settlementLeadDays: 4,
        });
        expect(cleanUiPrefs({autoRecognize: true, recognitionRows: "hide", settlementLookbackDays: 99999, settlementToleranceBps: -5})).toMatchObject({
            autoRecognize: true,
            recognitionRows: "hide",
            settlementLookbackDays: 3650,
            settlementToleranceBps: 0,
        });
        expect(cleanUiPrefs({autoRecognize: "yes", recognitionRows: "collapse"})).toMatchObject({autoRecognize: false, recognitionRows: "group"});
        expect(cleanUiPrefs({settlementLeadDays: 99}).settlementLeadDays).toBe(60);
        expect(cleanUiPrefs({settlementLeadDays: "x"}).settlementLeadDays).toBe(4);
    });

    it("defaults receivable matching to invoice numbers, keeps it pinnable, and cleans hand edits", () => {
        expect(defaultUiPrefs().receivableMatching).toBe("invoice-tag");
        expect(PINNABLE_UI_PREF_KEYS).toContain("receivableMatching");
        expect(cleanUiPrefs({receivableMatching: "links"}).receivableMatching).toBe("links");
        expect(cleanUiPrefs({receivableMatching: "fifo"}).receivableMatching).toBe("fifo");
        expect(cleanUiPrefs({receivableMatching: "FIFO"}).receivableMatching).toBe("invoice-tag");
        expect(cleanUiPrefs({receivableMatching: 1}).receivableMatching).toBe("invoice-tag");
    });

    it("defaults the journal to auto rows, detail off and signed amounts, and cleans hand edits", () => {
        expect(defaultUiPrefs()).toMatchObject({journalRows: "auto", journalDetail: false, journalAmounts: "signed", journalAutoRunning: false});
        expect(cleanUiPrefs({journalAutoRunning: true}).journalAutoRunning).toBe(true);
        expect(cleanUiPrefs({journalAutoRunning: "yes"}).journalAutoRunning).toBe(false);
        expect(cleanUiPrefs({journalRows: "compact", journalDetail: true, journalAmounts: "debitCredit"})).toMatchObject({
            journalRows: "compact",
            journalDetail: true,
            journalAmounts: "debitCredit",
        });
        expect(cleanUiPrefs({journalRows: "detail", journalDetail: "yes", journalAmounts: "drcr"})).toMatchObject({
            journalRows: "auto",
            journalDetail: false,
            journalAmounts: "signed",
        });
    });

    it("defaults bank sync off, every 6 hours, with no keep folder, reminding after 35 days, and cleans hand edits", () => {
        expect(defaultUiPrefs()).toMatchObject({
            autoSync: false,
            autoSyncEveryHours: 6,
            syncSourceDir: "",
            syncKeepSourceDays: 0,
            manualRemindDays: 35,
        });
        expect(cleanUiPrefs({manualRemindDays: 0})).toMatchObject({manualRemindDays: 1});
        expect(cleanUiPrefs({autoSync: true, autoSyncEveryHours: 1, syncSourceDir: "bank/feeds", syncKeepSourceDays: 99999})).toMatchObject({
            autoSync: true,
            autoSyncEveryHours: 3,
            syncSourceDir: "bank/feeds",
            syncKeepSourceDays: 3650,
        });
        for (const bad of ["/etc", "../outside", "a/../../b", " padded", "C:/x", 7]) {
            expect(cleanUiPrefs({syncSourceDir: bad}).syncSourceDir).toBe("");
        }
        expect(cleanUiPrefs({syncSourceDir: ""}).syncSourceDir).toBe("");
        expect(isOptionalRelDir("")).toBe(true);
        expect(isOptionalRelDir("../x")).toBe(false);
        expect(isRelDir("")).toBe(false);
        expect(isRelDir("imports/sync")).toBe(true);
        expect(isRelDir("a\\..\\b")).toBe(false);
    });

    it("cleans a stale theme to the default and clamps the scale", () => {
        expect(cleanUiPrefs({theme: "nord", uiScale: 125})).toMatchObject({theme: "nord", uiScale: 125});
        expect(cleanUiPrefs({theme: "solarized-dark", uiScale: 112.6})).toMatchObject({theme: "solarized-dark", uiScale: 113});
        expect(cleanUiPrefs({theme: "retired-theme", uiScale: 10})).toMatchObject({theme: "default", uiScale: 50});
        expect(cleanUiPrefs({theme: 3, uiScale: 9999})).toMatchObject({theme: "default", uiScale: 300});
        expect(cleanUiPrefs({uiScale: "big"}).uiScale).toBe(100);
    });

    it("migrates a blob's theme and scale like any other key", () => {
        expect(legacyUiPatch({theme: "dracula", uiScale: 400})).toEqual({theme: "dracula", uiScale: 300});
        expect(withoutLocalKeys({theme: "dracula", uiScale: 90}, ["theme"])).toEqual({uiScale: 90});
        expect(withoutUiFields({serverUrl: "http://x", theme: "nord", uiScale: 90})).toEqual({serverUrl: "http://x"});
    });

    it("migrates only the keys and column members a blob actually holds, cleaned", () => {
        const blob = {serverUrl: "http://x", serverToken: "t", insightsOpen: false, matchWindow: 90, columns: {status: false, bogus: true}, retiredKey: 1};
        expect(legacyUiPatch(blob)).toEqual({insightsOpen: false, matchWindow: 60, columns: {status: false}});
        expect(legacyUiPatch({serverUrl: "http://x"})).toEqual({});
        expect(legacyUiPatch({columns: {}})).toEqual({});
    });

    it("keeps a blob's null projection id as an explicit none", () => {
        expect(legacyUiPatch({lastProjectionId: null})).toEqual({lastProjectionId: null});
    });

    it("strips every UI field from a blob and keeps the rest", () => {
        const blob = {serverUrl: "http://x", serverToken: "t", insightsOpen: false, columns: {}, cashFlowChartMode: "source"};
        expect(withoutUiFields(blob)).toEqual({serverUrl: "http://x", serverToken: "t", cashFlowChartMode: "source"});
    });

    it("leaves the ledger's own keys out of a migration, column member by member", () => {
        const patch = {insightsOpen: false, matchWindow: 60, columns: {status: false, date: false}};
        expect(withoutLocalKeys(patch, ["matchWindow", "columns.status"])).toEqual({insightsOpen: false, columns: {date: false}});
        expect(withoutLocalKeys(patch, ["columns.status", "columns.date"])).toEqual({insightsOpen: false, matchWindow: 60});
        expect(withoutLocalKeys(patch, [])).toEqual(patch);
    });

    it("applies a patch to a full set of prefs, column member by member", () => {
        const applied = applyPatch(defaultUiPrefs(), {matchWindow: 6, columns: {amount: false}});
        expect(applied.matchWindow).toBe(6);
        expect(applied.columns).toEqual({...defaultUiPrefs().columns, amount: false});
    });

    it("merges pending saves key by key and column member by member", () => {
        const merged = mergePatch({matchWindow: 5, columns: {date: false}}, {matchWindow: 6, columns: {amount: false}, reviewMarkers: false});
        expect(merged).toEqual({matchWindow: 6, columns: {date: false, amount: false}, reviewMarkers: false});
        expect(mergePatch({}, {insightsOpen: true})).toEqual({insightsOpen: true});
    });
});
