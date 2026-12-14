// "Not set up on this device" is a normal state for shared books: it must
// never count as a problem, colour anything, or make a run read as failed.

import {describe, expect, it} from "vitest";
import {accountsSyncedHere, approveText, elsewhereText, notHereConnectionIds, sourceNeedsAttention, sourceNotice, sourcesRunHere} from "./device";
import {
    appleReceiptsWatch,
    conAuthProblem,
    elsewhereRun,
    fixtureRun,
    fixtureStatus,
    invoicesFetcher,
    payoutsFetcher,
    rejectedFetcher,
    reporterElsewhere,
    sharedFetcher,
} from "./fixtures";
import {placedProblems} from "./problemAction";
import {runToast, statusLine} from "./statusLine";
import type {WireProblem, WireSyncStatus} from "./types";

/** The fixture with its one connection set up on another device. */
function notHereStatus(): WireSyncStatus {
    const status = fixtureStatus();
    status.connections = status.connections.map((c) => ({...c, connected: false, state: "not-connected" as const, notOnThisDevice: true}));
    return status;
}

const notConnected = (): WireProblem => ({
    ...conAuthProblem(),
    code: "not-connected",
    message: "Not connected on this computer.",
    action: null,
    secondary: null,
});

describe("UNIT sync device sources", () => {
    it("maps each source state to its notice", () => {
        expect(sourceNotice(invoicesFetcher())).toEqual({type: "none"});
        const away = sourceNotice(payoutsFetcher());
        expect(away).toMatchObject({type: "notHere", dismissed: false, command: "ledgeline-fetcher auth add example-payouts"});
        expect(sourceNotice({...payoutsFetcher(), dismissed: true})).toMatchObject({type: "notHere", dismissed: true});
        expect(sourceNotice(rejectedFetcher())).toMatchObject({type: "problem", command: "ledgeline-fetcher auth add shop-orders"});
        expect(sourceNotice({...invoicesFetcher(), problem: {code: "missingFile", message: "gone"}})).toMatchObject({type: "problem", command: null});
    });

    it("counts only sources set up here, and only their real problems", () => {
        expect(sourceNeedsAttention(payoutsFetcher())).toBe(false);
        expect(sourceNeedsAttention(rejectedFetcher())).toBe(true);
        expect(sourceNeedsAttention({...rejectedFetcher(), enabled: false})).toBe(false);
        expect(sourceNeedsAttention(appleReceiptsWatch())).toBe(false);
        const status = fixtureStatus();
        expect(sourcesRunHere(status).map((s) => s.id)).toEqual(["acme-invoices", "apple-receipts"]);
    });

    it("asks to allow a fetcher added on another device, as a state rather than a problem", () => {
        expect(sourceNotice(sharedFetcher())).toMatchObject({type: "approve", hosts: ["api.example.com"], fingerprint: "0123456789abcdef"});
        expect(sourceNeedsAttention(sharedFetcher())).toBe(false);
        const status = fixtureStatus();
        status.sources = [...status.sources, sharedFetcher()];
        expect(sourcesRunHere(status).map((s) => s.id)).toEqual(["acme-invoices", "apple-receipts"]);
        expect(approveText(["api.example.com"])).toBe("Added on another device — contacts api.example.com.");
        expect(approveText(["a.test", "b.test", "c.test"])).toBe("Added on another device — contacts a.test, b.test and c.test.");
        expect(approveText([])).toBe("Added on another device, and not allowed to run here yet.");
    });
});

describe("UNIT sync device elsewhere", () => {
    it("says quietly that another device is running it, naming Reporter", () => {
        expect(elsewhereText(undefined)).toBeNull();
        expect(elsewhereText(reporterElsewhere())).toBe("Syncing on another device, in Ledgeline Reporter");
        expect(elsewhereText({app: "ledgeline", since: 1})).toBe("Syncing on another device");
        expect(elsewhereText({app: "unknown", since: 1})).toBe("Syncing on another device");
    });

    it("never makes a run left to another device read as failed", () => {
        expect(runToast(elsewhereRun())).toEqual({text: "Already syncing on another device.", review: 0, failed: false});
        const mixed = {...fixtureRun(), syncingElsewhere: elsewhereRun().syncingElsewhere};
        expect(runToast(mixed)).toMatchObject({text: "Synced 3 accounts · 9 new transactions · 2 syncing on another device", failed: false});
    });
});

describe("UNIT sync device connections", () => {
    it("finds the connections and accounts not set up here", () => {
        const status = notHereStatus();
        expect([...notHereConnectionIds(status)]).toEqual([status.connections[0].id]);
        expect(accountsSyncedHere(status)).toEqual([]);
        expect(accountsSyncedHere(fixtureStatus())).toHaveLength(2);
    });

    it("leaves their problems out of the Problems badge and drawer", () => {
        expect(placedProblems(fixtureStatus()).length).toBeGreaterThan(0);
        const status = notHereStatus();
        status.connections[0].problems = [notConnected()];
        expect(placedProblems(status)).toEqual([]);
    });

    it("says so in the status line, quietly", () => {
        expect(statusLine(notHereStatus(), 0)).toBe("Bank sync isn't set up on this device");
    });

    it("never makes a run read as failed", () => {
        const run = fixtureRun();
        run.ok = false;
        run.problems = [notConnected()];
        run.accounts = run.accounts.map((a) => ({...a, outcome: "skipped" as const, added: 0, held: 0, problem: notConnected()}));
        expect(runToast(run).failed).toBe(false);

        const failed = {...run, accounts: run.accounts.map((a) => ({...a, outcome: "failed" as const}))};
        expect(runToast(failed).failed).toBe(false);

        const real = {...run, problems: [conAuthProblem()]};
        expect(runToast(real)).toMatchObject({failed: true, text: `Sync failed: ${conAuthProblem().message}`});
    });
});
