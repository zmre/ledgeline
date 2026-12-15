// The assistant's decoders: strict on every field the engine always
// sends, lenient only on an event type a later work package adds.

import {describe, expect, it} from "vitest";
import {ApiShapeError} from "#ui/api/client.js";
import {
    decodeAiConfig,
    decodeAiStatus,
    decodeApprove,
    decodeCancelled,
    decodeChangesets,
    decodeDataset,
    decodeDiscovery,
    decodeEvent,
    trimmedNotice,
    EMPTY_REPLY_NOTICE,
    STALLED_NOTICE,
    decodeEvents,
    decodeProfile,
    decodeProposal,
    decodeSession,
    decodeTurn,
    decodeUndo,
    decodeViewSpec,
} from "./decode";
import {proposalBody} from "./proposals/fixtures";
import {amount, dataset, wireAmount, wireDataset} from "./results/fixtures";
import {configBody, hostedProfile, localProfile, OFF_STATUS, statusBody} from "./fixtures";

describe("UNIT assistant decode", () => {
    it("decodes a status, on and off", () => {
        expect(decodeAiStatus(statusBody())).toEqual(statusBody());
        expect(decodeAiStatus(OFF_STATUS)).toEqual(OFF_STATUS);
    });

    it("decodes a config with local and hosted profiles", () => {
        const body = configBody({profiles: [localProfile(), hostedProfile()], issues: ['profile "x": url is required'], keychain: false});
        expect(decodeAiConfig(body)).toEqual(body);
    });

    it("rejects an unknown kind, tier or network, naming the field", () => {
        expect(() => decodeProfile({...localProfile(), kind: "skynet"})).toThrow(/kind: unexpected value "skynet"/);
        expect(() => decodeProfile({...localProfile(), access: "admin"})).toThrow(/access/);
        expect(() => decodeProfile({...localProfile(), network: "lan"})).toThrow(/network/);
    });

    it("defaults a profile's tool rounds only when the engine leaves them out", () => {
        const older: Record<string, unknown> = {...localProfile()};
        delete older.maxToolRounds;
        expect(decodeProfile(older).maxToolRounds).toBe(10);
        expect(decodeProfile({...localProfile(), maxToolRounds: 0}).maxToolRounds).toBe(0);
        expect(() => decodeProfile({...localProfile(), maxToolRounds: "5"})).toThrow(/maxToolRounds/);
    });

    it("rejects a missing field rather than defaulting it", () => {
        const partial: Record<string, unknown> = {...localProfile()};
        delete partial.hasKey;
        expect(() => decodeProfile(partial)).toThrow(ApiShapeError);
        expect(() => decodeAiStatus({...statusBody(), enabled: "yes"})).toThrow(/enabled: expected a boolean/);
        expect(() => decodeAiStatus(null)).toThrow(/expected an object/);
    });

    it("decodes a check, with and without what it found", () => {
        const found = {
            reachable: true,
            checked: true,
            models: ["a", "b"],
            modelFound: false,
            capabilities: {tools: true, vision: true, contextWindow: null},
            message: null,
        };
        expect(decodeDiscovery(found)).toEqual(found);
        const hosted = {
            reachable: false,
            checked: false,
            models: [],
            modelFound: null,
            capabilities: {tools: true, vision: true, contextWindow: null},
            message: "not asked",
        };
        expect(decodeDiscovery(hosted)).toEqual(hosted);
        expect(() => decodeDiscovery({...found, models: [1]})).toThrow(/models\[0\]/);
    });

    it("decodes a session", () => {
        const body = {id: "s1", profile: localProfile(), capabilities: {tools: true, vision: false, contextWindow: 8192}, promptVersion: 1};
        expect(decodeSession(body)).toEqual(body);
    });

    it("decodes every event type", () => {
        const events = [
            {seq: 1, type: "turnStart", turn: 1, text: "hi"},
            {seq: 2, type: "text", text: "Hello"},
            {seq: 3, type: "reasoning", text: "thinking"},
            {seq: 4, type: "toolCall", id: "c1", name: "search_docs", arguments: {query: "forecast"}},
            {seq: 5, type: "toolResult", id: "c1", name: "search_docs", ok: true, summary: "3 sections", sent: "…"},
            {seq: 6, type: "notice", text: "note"},
            {seq: 7, type: "error", message: "boom"},
            {seq: 8, type: "turnEnd", reason: "stepLimit"},
        ];
        expect(decodeEvents({events, next: 8, busy: false})).toEqual({events, next: 8, busy: false});
    });

    it("keeps tool arguments of any JSON shape, including null", () => {
        expect(decodeEvent({seq: 1, type: "toolCall", id: "c", name: "n", arguments: null})).toMatchObject({arguments: null});
        expect(() => decodeEvent({seq: 1, type: "toolCall", id: "c", name: "n"})).toThrow(/arguments/);
    });

    it("decodes an unknown event type as unknown, so a newer engine doesn't break an older screen", () => {
        expect(decodeEvent({seq: 9, type: "attachment", id: "a1"})).toEqual({seq: 9, type: "unknown", name: "attachment"});
    });

    it("rejects a known event with a bad field", () => {
        expect(() => decodeEvent({seq: 1, type: "turnEnd", reason: "exploded"})).toThrow(/reason/);
        expect(() => decodeEvent({seq: "1", type: "text", text: "x"})).toThrow(/seq/);
        expect(() => decodeEvents({events: [], next: 0})).toThrow(/busy/);
    });

    it("decodes the small answers", () => {
        expect(decodeTurn({turn: 3})).toBe(3);
        expect(decodeCancelled({cancelled: false})).toBe(false);
        expect(() => decodeTurn({})).toThrow(ApiShapeError);
    });

    describe("results", () => {
        it("decodes dataset, view and unverified events", () => {
            expect(decodeEvent({seq: 1, type: "dataset", id: "d3", title: "Spending", rows: 214})).toEqual({
                seq: 1,
                type: "dataset",
                id: "d3",
                title: "Spending",
                rows: 214,
            });
            expect(decodeEvent({seq: 2, type: "view", dataset: "d3", title: "Spending", spec: {kind: "table"}})).toEqual({
                seq: 2,
                type: "view",
                dataset: "d3",
                title: "Spending",
                spec: {kind: "table"},
            });
            expect(decodeEvent({seq: 3, type: "view", dataset: "d3", title: "T", spec: {kind: "stacked_bar", x: "month", y: ["a", "b"]}})).toMatchObject({
                spec: {kind: "stacked_bar", x: "month", y: ["a", "b"]},
            });
            expect(decodeEvent({seq: 4, type: "unverified", numbers: ["$999.99"]})).toEqual({seq: 4, type: "unverified", numbers: ["$999.99"]});
            expect(decodeEvent({seq: 5, type: "trimmed", dropped: 2})).toEqual({seq: 5, type: "notice", text: trimmedNotice(2)});
            expect(decodeEvent({seq: 6, type: "emptyReply", retried: true})).toEqual({seq: 6, type: "notice", text: EMPTY_REPLY_NOTICE});
            expect(decodeEvent({seq: 7, type: "emptyReply", retried: false})).toEqual({seq: 7, type: "unknown", name: "emptyReply"});
            expect(decodeEvent({seq: 8, type: "stalled"})).toEqual({seq: 8, type: "notice", text: STALLED_NOTICE});
            expect(trimmedNotice(1)).toMatch(/^The first exchange of this chat no longer fit/);
        });

        it("rejects a view spec the screen can't draw", () => {
            expect(() => decodeViewSpec({kind: "scatter", x: "a", y: ["b"]})).toThrow(/kind/);
            expect(() => decodeViewSpec({kind: "bar", x: "a", y: []})).toThrow(/at least one/);
            expect(() => decodeViewSpec({kind: "line", y: ["b"]})).toThrow(/ x/);
        });

        it("decodes a dataset page, exact amounts and all", () => {
            expect(decodeDataset(wireDataset())).toEqual(dataset());
            expect(decodeDataset(wireDataset({command: null})).command).toBeNull();
        });

        it("keeps every commodity of a mixed amount cell", () => {
            const raw = wireDataset({rows: [["x", null, wireAmount("$1, 2 EUR", ["$", "100", 2], ["EUR", "200", 2]), 1]]});
            expect(decodeDataset(raw).rows[0][2]).toEqual(amount("$1, 2 EUR", ["$", 100n, 2], ["EUR", 200n, 2]));
        });

        it("checks each cell against its column's kind", () => {
            expect(() => decodeDataset(wireDataset({rows: [[1, "2026-01-01", null, 1]]}))).toThrow(/rows\[0\]\[0\]: expected a string/);
            expect(() => decodeDataset(wireDataset({rows: [["x", null, "$5", 1]]}))).toThrow(/rows\[0\]\[2\]: expected an object/);
            expect(() => decodeDataset(wireDataset({rows: [["x", null, null, 1.5]]}))).toThrow(/whole number/);
            expect(() => decodeDataset(wireDataset({rows: [["x", null, wireAmount("$x", ["$", "1.5", 2]), 1]]}))).toThrow(/mantissa/);
        });

        it("rejects a ragged row, an unknown column kind, and a missing field", () => {
            expect(() => decodeDataset(wireDataset({rows: [["x"]]}))).toThrow(/expected 4 cells, got 1/);
            expect(() => decodeDataset(wireDataset({columns: [{name: "a", kind: "money"}], rows: []}))).toThrow(/kind/);
            const partial = wireDataset();
            delete partial.truncated;
            expect(() => decodeDataset(partial)).toThrow(/truncated/);
        });
    });

    describe("proposals and changesets", () => {
        it("decodes proposal and proposalState events", () => {
            expect(decodeEvent({seq: 1, type: "proposal", id: "p1", title: "T", approvable: false, files: 2, failed: ["hledger check"]})).toEqual({
                seq: 1,
                type: "proposal",
                id: "p1",
                title: "T",
                approvable: false,
                files: 2,
                failed: ["hledger check"],
            });
            for (const state of [
                {state: "pending"},
                {state: "applied", changeset: "c9"},
                {state: "discarded"},
                {state: "superseded", by: "p2"},
                {state: "sentBack"},
            ]) {
                expect(decodeEvent({seq: 2, type: "proposalState", id: "p1", state})).toEqual({seq: 2, type: "proposalState", id: "p1", state});
            }
            expect(() => decodeEvent({seq: 2, type: "proposalState", id: "p1", state: {state: "approved"}})).toThrow(/state/);
            expect(() => decodeEvent({seq: 2, type: "proposalState", id: "p1", state: {state: "applied"}})).toThrow(/changeset/);
        });

        it("decodes a proposal body, checks not run included", () => {
            expect(decodeProposal(proposalBody())).toEqual(proposalBody());
        });

        it("reads a note on a check, and a check saved before notes as none", () => {
            const note = {name: "Accounts left declared but unused", ok: null, detail: "x", declared: false, note: true};
            expect(decodeProposal({...proposalBody(), checks: [note]}).checks).toEqual([note]);
            const old = {name: "x", ok: true, detail: "", declared: false};
            expect(decodeProposal({...proposalBody(), checks: [old]}).checks).toEqual([{...old, note: false}]);
            expect(() => decodeProposal({...proposalBody(), checks: [{...old, note: "yes"}]})).toThrow(/note/);
        });

        it("decodes the include lines a proposal adds or removes, dropping malformed ones (issue #157)", () => {
            const added = {file: "main.journal", change: "added", line: "include ../shared/rules.journal"};
            const removed = {file: "main.journal", change: "removed", line: "include prices.journal"};
            expect(decodeProposal({...proposalBody(), includeChanges: [added, removed]}).includeChanges).toEqual([added, removed]);
            const older: Record<string, unknown> = {...proposalBody()};
            delete older.includeChanges;
            expect(decodeProposal(older).includeChanges).toEqual([]);
            expect(decodeProposal({...proposalBody(), includeChanges: "include x.journal"}).includeChanges).toEqual([]);
            expect(
                decodeProposal({
                    ...proposalBody(),
                    includeChanges: [{...added, change: "changed"}, {...added, line: 7}, {change: "added", line: "include x.journal"}, null, removed],
                }).includeChanges
            ).toEqual([removed]);
        });

        it("reads a host file proposal's kind and report, and leaves both out of an ordinary one", () => {
            const plain = decodeProposal(proposalBody());
            expect("kind" in plain).toBe(false);
            expect("report" in plain).toBe(false);
            const block = decodeProposal({...proposalBody(), kind: "block", report: "reports/health.md"});
            expect(block.kind).toBe("block");
            expect(block.report).toBe("reports/health.md");
            const entries = decodeProposal({...proposalBody(), kind: "entries", report: null});
            expect(entries.kind).toBe("entries");
            expect(entries.report).toBeNull();
            expect(decodeProposal({...proposalBody(), kind: "files", report: null}).kind).toBe("files");
            expect("kind" in decodeProposal({...proposalBody(), kind: "macro"})).toBe(false);
            expect(() => decodeProposal({...proposalBody(), kind: "report", report: 7})).toThrow(/report/);
        });

        it("rejects a selection that names no edit, and a check without a verdict field", () => {
            expect(() => decodeProposal({...proposalBody(), selection: [3]})).toThrow(/not an edit/);
            expect(() => decodeProposal({...proposalBody(), checks: [{name: "x", detail: "", declared: false}]})).toThrow(/ok/);
        });

        it("decodes both approve outcomes", () => {
            expect(decodeApprove({applied: true, changeset: "c1", proposal: proposalBody()})).toEqual({
                applied: true,
                changeset: "c1",
                proposal: proposalBody(),
            });
            expect(decodeApprove({applied: false, restaged: true, message: "The books changed.", proposal: proposalBody()})).toEqual({
                applied: false,
                restaged: true,
                message: "The books changed.",
                proposal: proposalBody(),
            });
            expect(() => decodeApprove({applied: false, proposal: proposalBody()})).toThrow(/neither/);
        });

        it("decodes the changeset history and an undo", () => {
            const body = {changesets: [{id: "c1", title: "Split", appliedAt: "2026-11-27T10:00:00+00:00", files: ["main.journal"], undone: false}], keep: 50};
            expect(decodeChangesets(body)).toEqual(body);
            expect(decodeUndo({id: "c1", title: "Split", undone: true})).toEqual({id: "c1", title: "Split", undone: true});
            expect(() => decodeChangesets({changesets: [{id: "c1"}], keep: 50})).toThrow(/title/);
        });
    });
});
