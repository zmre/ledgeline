// Sync's wire checks and sentences: the top bar's status, and the toast
// after Sync now.
import {describe, expect, it} from "vitest";
import {NO_SYNC, ago, attention, isSyncRun, isSyncStatus, runToast, statusText, type SyncRun, type SyncStatus} from "./model";

const NOW = 1_788_264_000;
const status = (over: Partial<SyncStatus> = {}): SyncStatus => ({...NO_SYNC, available: true, ...over});
const run = (over: Partial<SyncRun> = {}): SyncRun => ({ok: true, imported: 0, needsPerson: [], syncingElsewhere: [], problems: [], ...over});

describe("the status", () => {
    it("says nothing for books without sync", () => {
        expect(statusText(NO_SYNC, NOW)).toBeNull();
    });

    it("says a run is going first, then another device, then when", () => {
        expect(statusText(status({running: true, syncingElsewhere: true}), NOW)).toBe("Syncing…");
        expect(statusText(status(), NOW, true)).toBe("Syncing…");
        expect(statusText(status({syncingElsewhere: true, lastRun: NOW - 60}), NOW)).toBe("Syncing on another device");
        expect(statusText(status({lastRun: NOW - 2 * 3600 - 5}), NOW)).toBe("Synced 2 h ago");
        expect(statusText(status(), NOW)).toBe("Not synced yet");
    });

    it("counts time roughly", () => {
        expect(ago(5)).toBe("just now");
        expect(ago(-30)).toBe("just now");
        expect(ago(5 * 60)).toBe("5 min ago");
        expect(ago(3600)).toBe("1 h ago");
        expect(ago(86_400 + 5)).toBe("1 day ago");
        expect(ago(3 * 86_400)).toBe("3 days ago");
    });
});

describe("the toast", () => {
    it("says what came in and what needs Ledgeline", () => {
        expect(runToast(run({imported: 5, needsPerson: ["source.a", "account.b"]}))).toEqual({
            text: "Imported 5 · 2 need attention — open Ledgeline",
            kind: "info",
        });
        expect(runToast(run({needsPerson: ["source.a"]})).text).toBe("Nothing new · 1 needs attention — open Ledgeline");
        expect(runToast(run()).text).toBe("Nothing new");
    });

    it("says another device has it when nothing came in", () => {
        const elsewhere = [{kind: "source", id: "a", app: "ledgeline", since: NOW}];
        expect(runToast(run({syncingElsewhere: elsewhere})).text).toBe("Syncing on another device");
    });

    it("is an error when something failed", () => {
        const failed = runToast(run({ok: false, problems: ["hledger isn't available", "x"]}));
        expect(failed.kind).toBe("error");
        expect(failed.text).toBe("Nothing new · Sync failed: hledger isn't available (and 1 more)");
    });

    it("words attention for one and many", () => {
        expect(attention(0)).toBeNull();
        expect(attention(1)).toBe("1 needs attention — open Ledgeline");
    });
});

describe("the wire", () => {
    it("checks the status and the run", () => {
        expect(isSyncStatus(status({lastRun: NOW}))).toBe(true);
        expect(isSyncStatus({...status(), lastRun: "now"})).toBe(false);
        expect(isSyncStatus(null)).toBe(false);
        expect(isSyncRun(run({needsPerson: ["source.a"]}))).toBe(true);
        expect(isSyncRun({...run(), needsPerson: [1]})).toBe(false);
    });
});
