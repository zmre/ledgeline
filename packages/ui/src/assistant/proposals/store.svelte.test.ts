// The proposals store over a scripted engine: the lifecycle of a proposal
// (read → approve → applied, or restaged when the books moved), refusals
// surfaced and the card re-read, one action at a time per proposal, discard
// and send-back, undo, and exactly what each action hands the engine.

import {describe, expect, it, vi} from "vitest";
import {ConflictError, NotFoundError} from "#ui/api/client.js";
import type {AssistantApi} from "../api";
import {pendingApi} from "../testApi";
import type {ApproveOutcome, WireChangesets, WireProposal} from "../types";
import {proposalBody} from "./fixtures";
import {AssistantProposals, PROPOSAL_GONE, type ProposalDeps} from "./store.svelte";

interface Harness {
    store: AssistantProposals;
    deps: ProposalDeps & {
        onProposal: ReturnType<typeof vi.fn>;
        onTurnStarted: ReturnType<typeof vi.fn>;
        onBooksChanged: ReturnType<typeof vi.fn>;
    };
}

function harness(api: Partial<AssistantApi> | null): Harness {
    const full: AssistantApi | null = api === null ? null : {...pendingApi(), ...api};
    const deps = {
        getApi: () => full,
        onProposal: vi.fn(),
        onTurnStarted: vi.fn(),
        onBooksChanged: vi.fn(),
    };
    return {store: new AssistantProposals(deps), deps};
}

/** A promise and the means to settle it from the test. */
function deferred<T>(): {promise: Promise<T>; resolve: (value: T) => void; reject: (error: unknown) => void} {
    let resolve!: (value: T) => void;
    let reject!: (error: unknown) => void;
    const promise = new Promise<T>((res, rej) => {
        resolve = res;
        reject = rej;
    });
    return {promise, resolve, reject};
}

const applied = (changeset = "c1"): ApproveOutcome => ({
    applied: true,
    changeset,
    proposal: proposalBody({state: {state: "applied", changeset}, approvable: false}),
});

const history = (undone = false): WireChangesets =>
    ({
        changesets: [{id: "c1", title: "Split the Apple charge", appliedAt: "2026-03-02T10:00:00Z", files: ["main.journal"], undone}],
        keep: 50,
    }) as WireChangesets;

describe("UNIT AssistantProposals — reading a proposal", () => {
    it("shows loading, then the engine's body", async () => {
        const answer = deferred<WireProposal>();
        const proposal = vi.fn(() => answer.promise);
        const {store} = harness({proposal});
        const loading = store.load("s1", "p1", 7);
        expect(store.detailsOf("s1", "p1")).toEqual({status: "loading"});
        answer.resolve(proposalBody());
        await loading;
        expect(store.detailsOf("s1", "p1")).toEqual({status: "ready", data: proposalBody()});
        expect(proposal).toHaveBeenCalledWith("s1", "p1");
    });

    it("reads once per revision, and again when the revision moves (the books changed and it was restaged)", async () => {
        const proposal = vi.fn(async () => proposalBody());
        const {store} = harness({proposal});
        await store.load("s1", "p1", 7);
        await store.load("s1", "p1", 7);
        expect(proposal).toHaveBeenCalledTimes(1);

        proposal.mockResolvedValueOnce(proposalBody({edits: ["Edit #13 2026-03-01 Apple (1 changes)"], selection: [0]}));
        await store.load("s1", "p1", 8);
        expect(proposal).toHaveBeenCalledTimes(2);
        const details = store.detailsOf("s1", "p1");
        expect(details?.status === "ready" && details.data.edits).toEqual(["Edit #13 2026-03-01 Apple (1 changes)"]);
    });

    it("keeps showing the old body while a newer revision is read (no flash of loading)", async () => {
        const second = deferred<WireProposal>();
        const proposal = vi.fn().mockResolvedValueOnce(proposalBody()).mockReturnValueOnce(second.promise);
        const {store} = harness({proposal});
        await store.load("s1", "p1", 1);
        const reading = store.load("s1", "p1", 2);
        expect(store.detailsOf("s1", "p1")?.status).toBe("ready");
        second.resolve(proposalBody({title: "Split it three ways"}));
        await reading;
        const details = store.detailsOf("s1", "p1");
        expect(details?.status === "ready" && details.data.title).toBe("Split it three ways");
    });

    it("drops an answer for a revision that has since moved on", async () => {
        const old = deferred<WireProposal>();
        const proposal = vi
            .fn()
            .mockReturnValueOnce(old.promise)
            .mockResolvedValueOnce(proposalBody({title: "Newer"}));
        const {store} = harness({proposal});
        const first = store.load("s1", "p1", 1);
        await store.load("s1", "p1", 2);
        old.resolve(proposalBody({title: "Older"}));
        await first;
        const details = store.detailsOf("s1", "p1");
        expect(details?.status === "ready" && details.data.title).toBe("Newer");
    });

    it("says a proposal the engine no longer keeps is gone, and other failures as a sentence", async () => {
        const proposal = vi.fn().mockRejectedValueOnce(new NotFoundError("no such proposal")).mockRejectedValueOnce(new Error("the engine is not running"));
        const {store} = harness({proposal});
        await store.load("s1", "p1", 1);
        expect(store.detailsOf("s1", "p1")).toEqual({status: "gone", message: PROPOSAL_GONE});
        await store.load("s1", "p2", 1);
        expect(store.detailsOf("s1", "p2")).toEqual({status: "error", message: "The engine is not running."});
    });

    it("tries again after an error, even at the same revision", async () => {
        const proposal = vi.fn().mockRejectedValueOnce(new Error("timeout")).mockResolvedValueOnce(proposalBody());
        const {store} = harness({proposal});
        await store.load("s1", "p1", 1);
        await store.load("s1", "p1", 1);
        expect(proposal).toHaveBeenCalledTimes(2);
        expect(store.detailsOf("s1", "p1")?.status).toBe("ready");
    });

    it("does nothing without an engine", async () => {
        const {store} = harness(null);
        await store.load("s1", "p1", 1);
        expect(store.detailsOf("s1", "p1")).toBeNull();
        expect(await store.approve("s1", "p1")).toBe(false);
        expect(await store.discard("s1", "p1")).toBe(false);
        expect(await store.undo("c1")).toBe(false);
    });
});

describe("UNIT AssistantProposals — approving", () => {
    it("sends no edit list for the staged selection, adopts the applied body and re-reads the books once", async () => {
        const approve = vi.fn(async () => applied());
        const {store, deps} = harness({approve});
        expect(await store.approve("s1", "p1")).toBe(true);
        expect(approve).toHaveBeenCalledExactlyOnceWith("s1", "p1", undefined);
        const details = store.detailsOf("s1", "p1");
        expect(details?.status === "ready" && details.data.state).toEqual({state: "applied", changeset: "c1"});
        expect(deps.onProposal).toHaveBeenCalledExactlyOnceWith("s1", applied().proposal);
        expect(deps.onBooksChanged).toHaveBeenCalledTimes(1);
        expect(store.busyOf("s1", "p1")).toBeNull();
        expect(store.errorOf("s1", "p1")).toBeNull();
    });

    it("sends exactly the edits the user kept", async () => {
        const approve = vi.fn(async () => applied());
        const {store} = harness({approve});
        await store.approve("s1", "p1", [0, 2]);
        expect(approve).toHaveBeenCalledWith("s1", "p1", [0, 2]);
    });

    it("is busy while the write is in flight", async () => {
        const answer = deferred<ApproveOutcome>();
        const {store} = harness({approve: () => answer.promise});
        const approving = store.approve("s1", "p1");
        expect(store.busyOf("s1", "p1")).toBe("approve");
        answer.resolve(applied());
        await approving;
        expect(store.busyOf("s1", "p1")).toBeNull();
    });

    it("refuses a second approve (or a discard) while one is in flight: one write, one changeset", async () => {
        const answer = deferred<ApproveOutcome>();
        const approve = vi.fn(() => answer.promise);
        const discard = vi.fn(async () => proposalBody({state: {state: "discarded"}}));
        const {store, deps} = harness({approve, discard});
        const first = store.approve("s1", "p1");
        expect(await store.approve("s1", "p1")).toBe(false);
        expect(await store.discard("s1", "p1")).toBe(false);
        answer.resolve(applied());
        expect(await first).toBe(true);
        expect(approve).toHaveBeenCalledTimes(1);
        expect(discard).not.toHaveBeenCalled();
        expect(deps.onBooksChanged).toHaveBeenCalledTimes(1);
    });

    it("approves different proposals independently", async () => {
        const answers = [deferred<ApproveOutcome>(), deferred<ApproveOutcome>()];
        let call = 0;
        const approve = vi.fn(() => answers[call++].promise);
        const {store} = harness({approve});
        const one = store.approve("s1", "p1");
        const two = store.approve("s1", "p2");
        expect(approve).toHaveBeenCalledTimes(2);
        answers[0].resolve(applied("c1"));
        answers[1].resolve({...applied("c2"), proposal: proposalBody({id: "p2", state: {state: "applied", changeset: "c2"}})});
        expect(await one).toBe(true);
        expect(await two).toBe(true);
    });

    it("when the books changed since staging, writes nothing, shows the engine's notice and the restaged body", async () => {
        const restaged = proposalBody({edits: ["Edit #14 2026-03-01 Apple (1 changes)"], selection: [0]});
        const approve = vi
            .fn()
            .mockResolvedValueOnce({applied: false, restaged: true, message: "The books changed since this was checked; review it again.", proposal: restaged})
            .mockResolvedValueOnce(applied());
        const {store, deps} = harness({approve});
        expect(await store.approve("s1", "p1")).toBe(false);
        expect(store.noticeOf("s1", "p1")).toBe("The books changed since this was checked; review it again.");
        expect(store.detailsOf("s1", "p1")).toEqual({status: "ready", data: restaged});
        expect(deps.onProposal).toHaveBeenCalledWith("s1", restaged);
        expect(deps.onBooksChanged).not.toHaveBeenCalled();
        expect(store.errorOf("s1", "p1")).toBeNull();

        // Reviewed and approved again: the notice goes.
        expect(await store.approve("s1", "p1")).toBe(true);
        expect(store.noticeOf("s1", "p1")).toBeNull();
        expect(deps.onBooksChanged).toHaveBeenCalledTimes(1);
    });

    it("surfaces a refusal as a sentence, re-reads the card, and writes nothing", async () => {
        const approve = vi.fn().mockRejectedValue(new ConflictError("a check failed: journal parses"));
        const proposal = vi.fn(async () => proposalBody({approvable: false}));
        const {store, deps} = harness({approve, proposal});
        await store.load("s1", "p1", 7);
        expect(await store.approve("s1", "p1")).toBe(false);
        expect(store.errorOf("s1", "p1")).toBe("A check failed: journal parses.");
        expect(proposal).toHaveBeenCalledTimes(2);
        const details = store.detailsOf("s1", "p1");
        expect(details?.status === "ready" && details.data.approvable).toBe(false);
        expect(deps.onBooksChanged).not.toHaveBeenCalled();
        expect(store.busyOf("s1", "p1")).toBeNull();
    });

    it("after a refusal because it was applied elsewhere, shows it applied", async () => {
        const approve = vi.fn().mockRejectedValue(new ConflictError("this proposal is no longer open"));
        const proposal = vi.fn(async () => proposalBody({state: {state: "applied", changeset: "c9"}, approvable: false}));
        const {store} = harness({approve, proposal});
        expect(await store.approve("s1", "p1")).toBe(false);
        const details = store.detailsOf("s1", "p1");
        expect(details?.status === "ready" && details.data.state).toEqual({state: "applied", changeset: "c9"});
    });

    it("re-reads after each refusal, even twice in a row", async () => {
        const approve = vi.fn().mockRejectedValue(new ConflictError("the assistant is still answering"));
        const proposal = vi.fn(async () => proposalBody());
        const {store} = harness({approve, proposal});
        await store.approve("s1", "p1");
        await store.approve("s1", "p1");
        expect(proposal).toHaveBeenCalledTimes(2);
    });

    it("clears the last refusal when acting again", async () => {
        const approve = vi.fn().mockRejectedValueOnce(new ConflictError("a check failed")).mockResolvedValueOnce(applied());
        const {store} = harness({approve, proposal: async () => proposalBody()});
        await store.approve("s1", "p1");
        expect(store.errorOf("s1", "p1")).toBe("A check failed.");
        await store.approve("s1", "p1");
        expect(store.errorOf("s1", "p1")).toBeNull();
    });

    it("refreshes the history after a write when it is showing", async () => {
        const changesets = vi.fn(async () => history());
        const {store} = harness({approve: async () => applied(), changesets});
        await store.loadHistory();
        await store.approve("s1", "p1");
        await vi.waitFor(() => expect(changesets).toHaveBeenCalledTimes(2));
    });

    it("does not read the history after a write when it was never asked for", async () => {
        const changesets = vi.fn(async () => history());
        const {store} = harness({approve: async () => applied(), changesets});
        await store.approve("s1", "p1");
        expect(changesets).not.toHaveBeenCalled();
    });
});

describe("UNIT AssistantProposals — discard and send back", () => {
    it("discard adopts the discarded body and never touches the books", async () => {
        const discard = vi.fn(async () => proposalBody({state: {state: "discarded"}, approvable: false}));
        const {store, deps} = harness({discard});
        expect(await store.discard("s1", "p1")).toBe(true);
        expect(discard).toHaveBeenCalledExactlyOnceWith("s1", "p1");
        const details = store.detailsOf("s1", "p1");
        expect(details?.status === "ready" && details.data.state).toEqual({state: "discarded"});
        expect(deps.onProposal).toHaveBeenCalledTimes(1);
        expect(deps.onBooksChanged).not.toHaveBeenCalled();
    });

    it("a refused discard is surfaced like an approve's", async () => {
        const {store} = harness({discard: vi.fn().mockRejectedValue(new ConflictError("already applied")), proposal: async () => proposalBody()});
        expect(await store.discard("s1", "p1")).toBe(false);
        expect(store.errorOf("s1", "p1")).toBe("Already applied.");
    });

    it("send back trims the comment, sends none when blank, and follows the new turn", async () => {
        const sendBack = vi.fn(async () => 12);
        const {store, deps} = harness({sendBack});
        expect(await store.sendBack("s1", "p1", "  use expenses:software  ")).toBe(true);
        expect(sendBack).toHaveBeenLastCalledWith("s1", "p1", "use expenses:software");
        expect(deps.onTurnStarted).toHaveBeenLastCalledWith(12);
        await store.sendBack("s1", "p1", "   ");
        expect(sendBack).toHaveBeenLastCalledWith("s1", "p1", undefined);
        expect(deps.onBooksChanged).not.toHaveBeenCalled();
    });
});

describe("UNIT AssistantProposals — undo and history", () => {
    it("undo restores, marks it undone and re-reads the books", async () => {
        const undo = vi.fn(async () => ({id: "c1", title: "Split the Apple charge", undone: true}));
        const {store, deps} = harness({undo});
        expect(store.isUndone("c1")).toBe(false);
        expect(await store.undo("c1")).toBe(true);
        expect(undo).toHaveBeenCalledExactlyOnceWith("c1");
        expect(store.isUndone("c1")).toBe(true);
        expect(deps.onBooksChanged).toHaveBeenCalledTimes(1);
    });

    it("keeps an undo refusal verbatim (it names the files changed since)", async () => {
        const refusal = "main.journal changed since this was applied; undo it by hand";
        const {store, deps} = harness({undo: vi.fn().mockRejectedValue(new ConflictError(refusal))});
        expect(await store.undo("c1")).toBe(false);
        expect(store.undoErrors.c1).toBe(refusal);
        expect(store.isUndone("c1")).toBe(false);
        expect(deps.onBooksChanged).not.toHaveBeenCalled();
    });

    it("refuses a second undo of the same changeset while one is in flight", async () => {
        const answer = deferred<{id: string; title: string; undone: boolean}>();
        const undo = vi.fn(() => answer.promise);
        const {store} = harness({undo});
        const first = store.undo("c1");
        expect(store.undoing.c1).toBe(true);
        expect(await store.undo("c1")).toBe(false);
        answer.resolve({id: "c1", title: "t", undone: true});
        expect(await first).toBe(true);
        expect(undo).toHaveBeenCalledTimes(1);
        expect(store.undoing.c1).toBeUndefined();
    });

    it("reads the history, and says why it couldn't", async () => {
        const changesets = vi.fn().mockResolvedValueOnce(history(true)).mockRejectedValueOnce(new Error("engine stopped"));
        const {store} = harness({changesets});
        await store.loadHistory();
        expect(store.history).toEqual(history(true));
        expect(store.isUndone("c1")).toBe(true);
        expect(store.historyLoading).toBe(false);
        await store.loadHistory();
        expect(store.historyError).toBe("Engine stopped.");
        expect(store.history).toEqual(history(true));
    });
});

describe("UNIT AssistantProposals — a new chat", () => {
    it("forgets the cards, keeps what was undone, and drops answers still in flight", async () => {
        const late = deferred<WireProposal>();
        const proposal = vi.fn().mockResolvedValueOnce(proposalBody()).mockReturnValueOnce(late.promise);
        const {store} = harness({
            proposal,
            approve: async () => ({applied: false, restaged: true, message: "Changed.", proposal: proposalBody()}),
            undo: async () => ({id: "c1", title: "t", undone: true}),
        });
        await store.load("s1", "p1", 1);
        await store.approve("s1", "p1");
        await store.undo("c1");
        const reading = store.load("s1", "p2", 1);
        store.clear();
        late.resolve(proposalBody({id: "p2"}));
        await reading;
        expect(store.details).toEqual({});
        expect(store.notices).toEqual({});
        expect(store.isUndone("c1")).toBe(true);

        // The same revision is read again after a clear.
        proposal.mockResolvedValueOnce(proposalBody());
        await store.load("s1", "p1", 1);
        expect(proposal).toHaveBeenCalledTimes(3);
    });
});
