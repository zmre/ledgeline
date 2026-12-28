import {describe, expect, it} from "vitest";
import {ApiShapeError} from "#lib/api/client.js";
import {
    decodeAppleRules,
    decodeConnectResult,
    decodeLinkPreviews,
    decodeManualAccounts,
    decodeSharePreview,
    decodeSource,
    decodeSourceFiles,
    decodeSyncRun,
    decodeSyncStatus,
} from "./decode";
import {
    chaseRemote,
    elsewhereRun,
    fixtureManual,
    fixturePreviews,
    fixtureRun,
    fixtureSharePreview,
    fixtureStatus,
    reporterElsewhere,
    CONNECTION_ID,
} from "./fixtures";

/** Through JSON and back, as the wire would carry it. */
const wire = (value: unknown): unknown => JSON.parse(JSON.stringify(value));

describe("UNIT sync decode", () => {
    it("round-trips every fixture", () => {
        expect(decodeSyncStatus(wire(fixtureStatus()))).toEqual(fixtureStatus());
        expect(decodeSyncRun(wire(fixtureRun()))).toEqual(fixtureRun());
        expect(decodeLinkPreviews(wire({accounts: fixturePreviews()}))).toEqual(fixturePreviews());
        expect(decodeSharePreview(wire(fixtureSharePreview()))).toEqual(fixtureSharePreview());
        expect(decodeManualAccounts(wire({accounts: fixtureManual()}))).toEqual(fixtureManual());
        expect(decodeConnectResult(wire({connectionId: CONNECTION_ID, accounts: [chaseRemote()]}))).toEqual({
            connectionId: CONNECTION_ID,
            accounts: [chaseRemote()],
        });
    });

    it("reads what another device is running, on connections, sources and a run", () => {
        expect(decodeSyncRun(wire(elsewhereRun()))).toEqual(elsewhereRun());
        expect("syncingElsewhere" in decodeSyncRun(wire(fixtureRun()))).toBe(false);
        const status = wire(fixtureStatus()) as {connections: Record<string, unknown>[]; sources: Record<string, unknown>[]};
        status.connections[0].syncingElsewhere = reporterElsewhere();
        status.sources[0].syncingElsewhere = {app: "some-future-app", since: 5};
        const decoded = decodeSyncStatus(status);
        expect(decoded.connections[0].syncingElsewhere).toEqual(reporterElsewhere());
        expect(decoded.sources[0].syncingElsewhere).toEqual({app: "unknown", since: 5});
        expect("syncingElsewhere" in decodeSyncStatus(wire(fixtureStatus())).connections[0]).toBe(false);
        status.connections[0].syncingElsewhere = {app: "reporter"};
        expect(() => decodeSyncStatus(status)).toThrow(/syncingElsewhere since/);
    });

    it("keeps the requested uncategorized count when the server sends it", () => {
        const run = fixtureRun();
        run.accounts[0].uncategorized = 2;
        expect(decodeSyncRun(wire(run)).accounts[0].uncategorized).toBe(2);
    });

    it("names the field that broke", () => {
        const status = wire(fixtureStatus()) as {connections: {state: string}[]};
        status.connections[0].state = "fine";
        expect(() => decodeSyncStatus(status)).toThrow(ApiShapeError);
        expect(() => decodeSyncStatus(status)).toThrow(/state/);
        expect(() => decodeSyncStatus({...fixtureStatus(), accounts: null})).toThrow(/accounts/);
        expect(() => decodeSyncStatus(null)).toThrow(ApiShapeError);
    });

    it("reads an engine that predates sources as having none", () => {
        const old = wire(fixtureStatus()) as Record<string, unknown>;
        delete old.sources;
        expect(decodeSyncStatus(old).sources).toEqual([]);
    });

    it("keeps optional source fields absent, and the device flags when sent", () => {
        const bare = {id: "a", kind: "csv", label: "A", watch: "in/*.csv", rules: "a.rules", target: "x.journal", enabled: true};
        expect(decodeSource(bare)).toEqual(bare);
        expect(decodeSource({...bare, lastRun: null, problem: null})).toEqual(bare);
        expect(decodeSource({...bare, dismissed: true}).dismissed).toBe(true);
        expect(() => decodeSource({...bare, kind: "ftp"})).toThrow(/kind/);
        expect(() => decodeSource({...bare, problem: {code: "nope", message: "x"}})).toThrow(/problem code/);
        const approve = {code: "needsApproval", message: "m", hosts: ["api.example.com"], fingerprint: "0123456789abcdef"};
        expect(decodeSource({...bare, problem: approve}).problem).toEqual(approve);
        const idOffer = {line: "dedup uid %id", revision: "fedcba9876543210"};
        expect(decodeSource({...bare, idOffer}).idOffer).toEqual(idOffer);
        expect("idOffer" in decodeSource(bare)).toBe(false);
        expect(decodeSource({...bare, problem: {code: "error", message: "m"}}).problem).toEqual({code: "error", message: "m"});
        expect(() => decodeSource({...bare, problem: {...approve, hosts: [1]}})).toThrow(/hosts/);
        const status = wire(fixtureStatus()) as {connections: Record<string, unknown>[]};
        status.connections[0].notOnThisDevice = true;
        status.connections[0].dismissed = false;
        expect(decodeSyncStatus(status).connections[0]).toMatchObject({notOnThisDevice: true, dismissed: false});
        expect("notOnThisDevice" in decodeSyncStatus(wire(fixtureStatus())).connections[0]).toBe(false);
    });

    it("takes picker files bare or wrapped", () => {
        expect(decodeSourceFiles(["a.rules"])).toEqual(["a.rules"]);
        expect(decodeSourceFiles({files: ["a.rules"]})).toEqual(["a.rules"]);
        expect(decodeSourceFiles({paths: ["b.rules"]})).toEqual(["b.rules"]);
        expect(() => decodeSourceFiles({files: [1]})).toThrow(ApiShapeError);
    });

    it("takes the Apple rules path the engine wrote, else the one asked for", () => {
        expect(decodeAppleRules({path: "x/apple.rules"}, "apple.rules")).toBe("x/apple.rules");
        expect(decodeAppleRules({ok: true}, "apple.rules")).toBe("apple.rules");
    });
});
