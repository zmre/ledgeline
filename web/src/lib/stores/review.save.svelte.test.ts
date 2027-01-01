// The review run AFTER ACTIONS: saves are optimistic and serial, their
// results reshape the run at once, a failure rewinds to the failed card
// with its edits intact, and a generation change re-validates the queue.

import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {ChangeCancelled} from "#lib/api/editFailure.js";
import {LedgelineApi} from "#lib/api/native.js";
import {connectFakeEngine} from "#lib/testing/fakeEngine.js";
import {deferred, queueItemWire, queuePageWire, reviewTxnWire, serveReview, similarWire, txnFixture} from "#lib/testing/reviewFixture.js";
import type {ReviewForm} from "#lib/review/types.js";
import {editing} from "./editing.svelte";
import {resetReview, review} from "./review.svelte";

const TAG = {op: "setTxnTag", name: "reviewed", value: "2026-10-30"} as const;
const COFFEE = {op: "setPostingAccount", posting: 0, account: "expenses:food:coffee"} as const;

const txn = (index: number) => txnFixture(index, `SQ *BLUE BOTTLE ${index} OAKLAND`);
const page = (kind: "unknowns" | "recents", indices: number[], generation = "g1") =>
    queuePageWire(
        kind,
        indices.map((index) => queueItemWire(txn(index))),
        {generation}
    );
/** The batch's 200 for `edits`: each edited transaction categorised, with a new fingerprint. */
const landed = (edits: {index: number}[], generation = "g2", marks: {unknown?: boolean; reviewed?: boolean} = {}) => ({
    generation,
    edited: edits.map(({index}) =>
        reviewTxnWire(txnFixture(index, `SQ *BLUE BOTTLE ${index} OAKLAND`, "expenses:food:coffee"), {
            unknown: marks.unknown ?? false,
            reviewed: marks.reviewed ?? false,
            fingerprint: `fp-${index}-1`,
        })
    ),
});

beforeEach(async () => {
    resetReview();
    editing.clearNotice();
    await connectFakeEngine();
});
afterEach(() => vi.unstubAllGlobals());

describe("UNIT review saves", () => {
    it("advances at once, sends the card's fingerprint, and marks the card saved when the write lands", async () => {
        const hold = deferred<unknown>();
        const seen = serveReview({queue: () => page("unknowns", [1, 2, 3]), batch: () => hold.promise});
        await review.open("unknowns");
        const result = review.save([COFFEE, TAG]);
        // Optimistic: the next card is up before the engine has answered.
        expect(review.current?.item.txn.index).toBe(2);
        expect(review.saving).toBe(1);
        expect(review.cards[0]?.status).toBe("saving");
        const sent = seen.find((r) => r.url.pathname.endsWith("/batch"))?.body;
        expect(sent).toEqual({edits: [{index: 1, fingerprint: "fp-1-0", ops: [COFFEE, TAG]}]});
        hold.resolve(landed([{index: 1}], "g2", {reviewed: true}));
        expect(await result).toEqual({ok: true});
        expect(review.saving).toBe(0);
        expect(review.cards[0]).toMatchObject({status: "saved", draft: null});
        expect(review.cards[0]?.item.fingerprint).toBe("fp-1-1");
        expect(review.tally.saved).toBe(1);
    });

    it("D5a, Unknowns: queued cards a similar-apply categorised leave the run, and the cursor skips them", async () => {
        const hold = deferred<unknown>();
        const seen = serveReview({queue: () => page("unknowns", [1, 2, 3, 4]), batch: () => hold.promise});
        await review.open("unknowns");
        const similar = [2, 3].map((index) => ({txn: review.cards[index - 1]!.item, ops: [COFFEE]}));
        const result = review.save([COFFEE, TAG], similar);
        // The cards this batch is fixing are skipped by the optimistic advance.
        expect(review.current?.item.txn.index).toBe(4);
        expect(seen.find((r) => r.url.pathname.endsWith("/batch"))?.body).toMatchObject({
            edits: [{index: 1}, {index: 2, fingerprint: "fp-2-0", ops: [COFFEE]}, {index: 3}],
        });
        hold.resolve(landed([{index: 1}, {index: 2}, {index: 3}]));
        await result;
        expect(review.cards.map((card) => card.item.txn.index)).toEqual([1, 4]);
        expect(review.tally).toEqual({saved: 1, skipped: 0, fixed: 2});
        expect(review.current?.item.txn.index).toBe(4);
        expect(review.position).toBe(2);
        expect(review.count).toBe(2);
    });

    it("D5a, Recents: a touched queued card stays, showing the change and which card made it", async () => {
        serveReview({queue: () => page("recents", [1, 2, 3]), batch: (body) => landed(body.edits)});
        await review.open("recents");
        await review.save([COFFEE, TAG], [{txn: review.cards[2]!.item, ops: [COFFEE]}]);
        expect(review.cards.map((card) => card.item.txn.index)).toEqual([1, 2, 3]);
        expect(review.cards[2]).toMatchObject({status: "open", updatedFrom: 1});
        expect(review.cards[2]?.item.txn.postings[0]?.account).toBe("expenses:food:coffee");
        expect(review.cards[2]?.item.fingerprint).toBe("fp-3-1");
        // The key and suggestions the queue served are kept.
        expect(review.cards[2]?.item.key).toBe("payee");
    });

    it("sends saves one at a time, in order", async () => {
        const first = deferred<unknown>();
        const seen = serveReview({
            queue: () => page("unknowns", [1, 2, 3]),
            batch: (body) => (body.edits[0]?.index === 1 ? first.promise : landed(body.edits, "g3")),
        });
        await review.open("unknowns");
        const one = review.save([TAG]);
        const two = review.save([TAG]);
        expect(review.saving).toBe(2);
        await Promise.resolve();
        expect(seen.filter((r) => r.url.pathname.endsWith("/batch"))).toHaveLength(1);
        first.resolve(landed([{index: 1}]));
        await Promise.all([one, two]);
        const batches = seen.filter((r) => r.url.pathname.endsWith("/batch")).map((r) => (r.body as {edits: {index: number}[]}).edits[0]?.index);
        expect(batches).toEqual([1, 2]);
        expect(review.generation).toBe("g3");
    });

    it("a failed save rewinds to its card with its draft and the error, and cancels what was queued behind it", async () => {
        const hold = deferred<unknown>();
        serveReview({
            queue: () => page("unknowns", [1, 2, 3]),
            batch: () => hold.promise,
        });
        await review.open("unknowns");
        const draft: ReviewForm = {
            date: "2026-10-01",
            date2: "",
            status: "unmarked",
            code: "",
            description: "Blue Bottle",
            comment: "",
            tags: [],
            postings: [],
        };
        review.setDraft(draft);
        const one = review.save([TAG]);
        const second: ReviewForm = {...draft, description: "Second"};
        review.setDraft(second);
        const two = review.save([TAG]);
        expect(review.current?.item.txn.index).toBe(3);
        hold.resolve(new Response("transaction #1 changed since it was loaded", {status: 409}));
        expect(await one).toMatchObject({ok: false, failure: {kind: "conflict"}});
        expect(await two).toMatchObject({ok: false});
        expect(review.current?.item.txn.index).toBe(1);
        expect(review.current).toMatchObject({status: "open", draft});
        expect(review.cards[1]).toMatchObject({status: "open", draft: second});
        expect(review.failure).toMatchObject({index: 1, failure: {kind: "conflict", message: "transaction #1 changed since it was loaded"}});
        expect(review.saving).toBe(0);
    });

    it("refuses to save a card the engine served without a fingerprint", async () => {
        serveReview({queue: () => queuePageWire("unknowns", [queueItemWire(txn(1), {fingerprint: null})])});
        await review.open("unknowns");
        expect(await review.save([TAG])).toMatchObject({ok: false, failure: {kind: "unavailable"}});
        expect(review.cursor).toBe(0);
    });

    it("re-validates on a generation change: drops what left, refreshes what changed, appends what is new", async () => {
        let generation = "g1";
        serveReview({
            queue: () =>
                generation === "g1"
                    ? page("unknowns", [1, 2, 3, 4])
                    : queuePageWire("unknowns", [queueItemWire(txn(1)), queueItemWire(txn(3), {fingerprint: "fp-3-9"}), queueItemWire(txn(5))], {
                          generation: "g9",
                      }),
        });
        await review.open("unknowns");
        review.skip();
        review.setDraft({date: "2026-10-01", date2: "", status: "unmarked", code: "", description: "typing", comment: "", tags: [], postings: []});
        review.go(2);
        review.setDraft({date: "2026-10-01", date2: "", status: "unmarked" as const, code: "", description: "stale", comment: "", tags: [], postings: []});
        review.go(1);
        generation = "g9";
        review.syncGeneration("g1");
        expect(review.generation).toBe("g1");
        review.syncGeneration("g9");
        await vi.waitFor(() => expect(review.generation).toBe("g9"));
        // 2 is on screen, so it stays; 4 left; 3 changed (draft dropped); 5 is new.
        expect(review.cards.map((card) => card.item.txn.index)).toEqual([1, 2, 3, 5]);
        expect(review.cards[0]?.status).toBe("skipped");
        expect(review.current?.item.txn.index).toBe(2);
        expect(review.current?.draft?.description).toBe("typing");
        expect(review.cards[2]).toMatchObject({draft: null});
        expect(review.cards[2]?.item.fingerprint).toBe("fp-3-9");
    });

    it("never grows a Recents run: the transaction a save lets into the top N is not appended", async () => {
        let after = false;
        serveReview({
            // Before: the top 3 are 1–3. After 1 is reviewed, 4 slides into the top 3.
            queue: () => (after ? page("recents", [2, 3, 4], "g2") : page("recents", [1, 2, 3])),
            batch: (body) => {
                after = true;
                return landed(body.edits, "g2", {reviewed: true});
            },
        });
        await review.open("recents", {limit: 3});
        await review.save([TAG]);
        await vi.waitFor(() => expect(review.generation).toBe("g2"));
        expect(review.cards.map((card) => card.item.txn.index)).toEqual([1, 2, 3]);
        expect(review.count).toBe(3);
    });

    it("re-validates in the background after a save", async () => {
        let after = false;
        const seen = serveReview({
            queue: () => (after ? page("unknowns", [2, 3], "g2") : page("unknowns", [1, 2, 3])),
            batch: (body) => {
                after = true;
                return landed(body.edits);
            },
        });
        await review.open("unknowns");
        await review.save([COFFEE, TAG]);
        await vi.waitFor(() => expect(seen.filter((r) => r.url.pathname.endsWith("/api/review/queue"))).toHaveLength(2));
        expect(review.cards.map((card) => card.item.txn.index)).toEqual([1, 2, 3]);
        expect(review.cards[0]?.status).toBe("saved");
    });

    it("keeps each similar set through a save's new generation until its refetch lands, less what the save edited", async () => {
        let generation = "g1";
        const late = deferred<void>();
        const sibling = (index: number) => reviewTxnWire(txn(index), {fingerprint: `fp-${index}-0`});
        serveReview({
            queue: () => page("unknowns", [1, 2, 3], generation),
            // Card 2's first request (at g1) answers only after the save's refetch has.
            similar: async (index) => {
                const at = generation;
                if (index === 2 && at === "g1") await late.promise;
                return similarWire(index, [sibling(11), sibling(12)], {generation: at});
            },
            batch: () => {
                generation = "g2";
                return landed([{index: 1}, {index: 11}], "g2", {reviewed: true});
            },
        });
        await review.open("unknowns");
        await vi.waitFor(() => expect(review.similar(1)).not.toBeNull());
        await vi.waitFor(() => expect(review.similar(3)).toBeNull());
        const result = review.save([COFFEE, TAG], [{txn: review.similar(1)!.candidates[0]!, ops: [COFFEE]}]);
        expect(await result).toEqual({ok: true});
        // Card 1's set is held at g1 still, less #11 (the save moved it): never null in between.
        expect(review.similar(1)?.generation).toBe("g1");
        expect(review.similar(1)?.candidates.map((candidate) => candidate.txn.index)).toEqual([12]);
        expect(review.similar(1)?.total).toBe(1);
        // Card 2's refetch at g2 lands; then its g1 request, late, must not replace it.
        await vi.waitFor(() => expect(review.similar(2)?.generation).toBe("g2"));
        late.resolve();
        await new Promise((resolve) => setTimeout(resolve, 0));
        expect(review.similar(2)?.generation).toBe("g2");
    });

    it("drops a similar set requested before a save that lands after it, and keeps the refetch in flight", async () => {
        let generation = "g1";
        const late = deferred<void>();
        const refetch = deferred<void>();
        const asked: string[] = [];
        const sibling = (index: number) => reviewTxnWire(txn(index), {fingerprint: `fp-${index}-0`});
        serveReview({
            queue: () => page("unknowns", [1, 2, 3], generation),
            // Card 2's request at g1 answers after the save has landed, while its refetch at g2 is still out.
            similar: async (index) => {
                const at = generation;
                if (index === 2) asked.push(at);
                if (index === 2 && at === "g1") await late.promise;
                if (index === 2 && at === "g2") await refetch.promise;
                return similarWire(index, [sibling(11), sibling(12)], {generation: at});
            },
            batch: () => {
                generation = "g2";
                return landed([{index: 1}, {index: 11}], "g2", {reviewed: true});
            },
        });
        await review.open("unknowns");
        await vi.waitFor(() => expect(review.similar(1)).not.toBeNull());
        expect(await review.save([COFFEE, TAG], [{txn: review.similar(1)!.candidates[0]!, ops: [COFFEE]}])).toEqual({ok: true});
        await vi.waitFor(() => expect(asked).toEqual(["g1", "g2"]));

        // The g1 answer lands first: it still lists #11, which the save just categorised.
        late.resolve();
        await new Promise((resolve) => setTimeout(resolve, 0));
        expect(review.similar(2)).toBeNull();
        // The refetch is still the one in flight: asking again doesn't send another.
        void review.loadSimilar(2);
        await new Promise((resolve) => setTimeout(resolve, 0));
        expect(asked).toEqual(["g1", "g2"]);

        refetch.resolve();
        await vi.waitFor(() => expect(review.similar(2)?.generation).toBe("g2"));
    });
});

describe("UNIT review saves — after the run is closed", () => {
    const batches = (seen: ReturnType<typeof serveReview>) =>
        seen.filter((r) => r.url.pathname.endsWith("/batch")).map((r) => (r.body as {edits: {index: number}[]}).edits[0]?.index);
    const infos = (seen: ReturnType<typeof serveReview>) => seen.filter((r) => r.url.pathname.endsWith("/api/journal")).length;

    it("still writes every save queued before the close, then reads the journal again", async () => {
        const first = deferred<unknown>();
        const seen = serveReview({
            queue: () => page("unknowns", [1, 2, 3]),
            batch: (body) => (body.edits[0]?.index === 1 ? first.promise : landed(body.edits, "g3")),
        });
        await review.open("unknowns");
        const saves = [review.save([TAG]), review.save([TAG]), review.save([TAG])];
        review.close();
        expect(review.kind).toBeNull();
        expect(review.saving).toBe(0);
        const before = infos(seen);
        first.resolve(landed([{index: 1}]));
        expect(await Promise.all(saves)).toEqual([{ok: true}, {ok: true}, {ok: true}]);
        await review.settled();
        expect(batches(seen)).toEqual([1, 2, 3]);
        expect(review.cards).toEqual([]);
        expect(infos(seen)).toBeGreaterThan(before);
        expect(editing.notice).toBeNull();
    });

    it("reports a save that fails after the close, and still tries the ones behind it", async () => {
        const seen = serveReview({
            queue: () => page("unknowns", [1, 2, 3]),
            batch: (body) =>
                body.edits[0]?.index === 2 ? landed(body.edits, "g3") : new Response(`transaction #${body.edits[0]?.index} changed`, {status: 409}),
        });
        await review.open("unknowns");
        const saves = [review.save([TAG]), review.save([TAG]), review.save([TAG])];
        review.close();
        expect((await Promise.all(saves)).map((result) => result.ok)).toEqual([false, true, false]);
        await review.settled();
        expect(batches(seen)).toEqual([1, 2, 3]);
        expect(editing.notice?.message).toBe("2 reviewed transactions weren't saved: transaction #1 changed");
    });

    it("says a save failed though the one before it was backed out of", async () => {
        const seen = serveReview({
            queue: () => page("unknowns", [1, 2]),
            batch: () => new Response("transaction #2 changed", {status: 409}),
        });
        await review.open("unknowns");
        // The person answers "Don't save" to the first.
        const asked = vi.spyOn(LedgelineApi.prototype, "batchTransactions").mockRejectedValueOnce(new ChangeCancelled());
        const saves = [review.save([TAG]), review.save([TAG])];
        review.close();
        expect((await Promise.all(saves)).map((result) => result.ok)).toEqual([false, false]);
        await review.settled();
        asked.mockRestore();
        expect(batches(seen)).toEqual([2]);
        expect(editing.notice).toEqual({kind: "conflict", message: "1 reviewed transaction wasn't saved: transaction #2 changed"});
    });

    it("stops asking an engine it can't reach, and counts what is left as unsaved", async () => {
        let asked = 0;
        serveReview({
            queue: () => page("unknowns", [1, 2]),
            batch: () => {
                asked += 1;
                return Promise.reject(new TypeError("fetch failed"));
            },
        });
        await review.open("unknowns");
        const saves = [review.save([TAG]), review.save([TAG])];
        review.close();
        expect((await Promise.all(saves)).map((result) => result.ok)).toEqual([false, false]);
        await review.settled();
        expect(asked).toBe(1);
        expect(editing.notice?.message).toMatch(/^2 reviewed transactions weren't saved: /);
    });

    it("a run opened meanwhile counts only its own saves", async () => {
        const first = deferred<unknown>();
        serveReview({queue: () => page("unknowns", [1, 2, 3]), batch: (body) => (body.edits[0]?.index === 1 ? first.promise : landed(body.edits, "g3"))});
        await review.open("unknowns");
        void review.save([TAG]);
        review.close();
        await review.open("unknowns");
        expect(review.saving).toBe(0);
        review.go(1);
        const own = review.save([TAG]);
        expect(review.saving).toBe(1);
        first.resolve(landed([{index: 1}]));
        expect(await own).toEqual({ok: true});
        expect(review.saving).toBe(0);
        expect(review.cards.find((card) => card.item.txn.index === 2)?.status).toBe("saved");
    });
});
