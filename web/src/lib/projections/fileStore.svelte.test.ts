// `fileStore.checkDisk` — how the tab learns that the open scenario file was
// edited in another program — driven through the REAL `LedgelineApi` against a
// stubbed `fetch`, as `scenarioStore.svelte.test.ts` is.
//
// The engine's journal watcher never sees a scenario file (the main journal
// does not include it), so this re-read is the only way such an edit reaches
// the tab. What is pinned here:
//
//   1. a different revision is a change, the same one is not;
//   2. the check adopts NOTHING — in particular the held revision is not moved,
//      which is what makes a save of edits made before the change a 409 rather
//      than a silent overwrite;
//   3. an answer that a load or save has overtaken is dropped, never reported.

import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {connectFakeEngine, FAKE_ENGINE} from "#lib/testing/fakeEngine.js";
import {fileStore} from "./fileStore.svelte";
import {emptyScenario} from "./scenarioModel";

const ID = "projection-plan.journal";
const ROUTE = `/api/projections/${ID}`;

const amount = (mantissa: string) => ({commodity: "$", quantity: {mantissa, places: 2}, precision: 2});

/** The wire body for the file, at `revision`, with rent at `mantissa`. Mutated between reads. */
const fileBody = (revision: string, mantissa: string) => ({
    id: ID,
    label: "plan",
    revision,
    writable: true,
    scenario: {
        name: "Plan",
        created: "2026-10-01",
        updated: "2026-10-01",
        lines: [
            {
                id: "rule:0:0",
                group: "rule:0",
                role: "flow",
                account: "expenses:rent",
                amount: amount(mantissa),
                period: {raw: "monthly", simple: "monthly", base: null, from: null, to: null},
                growth: null,
                opening: null,
                note: "",
                counter: null,
                gains: null,
                source: "journal",
                comment: "",
                ruleComment: "",
            },
        ],
        events: [],
        cash: null,
        autoRules: [],
        accountTypes: {},
        declarations: "",
        layout: [],
        comments: [],
        fixed: [],
    },
});

let onDisk = fileBody("fa-1", "420000");
/** Every PUT body the store sent. */
let puts: unknown[] = [];
/** Set to make the next GET wait until released. */
let gate: Promise<void> | null = null;
/** What `PUT /api/projections/default` answers next. */
let defaultAnswer: Response | (() => Response) = new Response("unset", {status: 500});
/** How many times the listing was read. */
let indexReads = 0;
/** Whether the engine's listing marks the file. */
let marked = false;
/** Set to make the next `PUT /api/projections/default` wait until released. */
let defaultGate: Promise<void> | null = null;
/** Set to make the next listing read wait until released. */
let indexGate: Promise<void> | null = null;

beforeEach(async () => {
    onDisk = fileBody("fa-1", "420000");
    puts = [];
    gate = null;
    defaultGate = null;
    indexGate = null;
    indexReads = 0;
    marked = false;
    await connectFakeEngine();
    vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
        if (String(url).endsWith("/api/projections/default")) {
            if (defaultGate !== null) await defaultGate;
            return typeof defaultAnswer === "function" ? defaultAnswer() : defaultAnswer;
        }
        if (String(url).endsWith("/api/projections")) {
            indexReads += 1;
            if (indexGate !== null) await indexGate;
            return Response.json({
                rootLabel: "books",
                editable: true,
                truncated: false,
                files: [
                    {id: ID, label: "plan", name: "Plan", created: null, updated: null, isProjection: true, sizeBytes: 1, writable: true, isDefault: marked},
                ],
                directories: [""],
                warnings: [],
            });
        }
        if (String(url).endsWith(ROUTE)) {
            if (init?.method === "PUT") {
                const body = JSON.parse(String(init.body)) as {revision: string};
                puts.push(body);
                // The engine's optimistic-concurrency check, in miniature.
                if (body.revision !== onDisk.revision) return new Response("changed on disk", {status: 409});
                onDisk = fileBody("fa-saved", "420000");
                return Response.json(onDisk);
            }
            if (gate !== null) await gate;
            return Response.json(onDisk);
        }
        return new Response(`no route for ${url}`, {status: 404});
    });
    fileStore.forget();
    const opened = await fileStore.open(FAKE_ENGINE, ID);
    if (!opened.ok) throw new Error(JSON.stringify(opened.failure));
});

afterEach(() => {
    fileStore.forget();
    vi.unstubAllGlobals();
});

describe("COMPONENT fileStore.checkDisk — edits made outside Ledgeline", () => {
    it("reports nothing when the file still has the revision the tab holds", async () => {
        expect(await fileStore.checkDisk(FAKE_ENGINE)).toEqual({kind: "unchanged"});
    });

    it("reports a change, with the file as it now reads, when the revision moved", async () => {
        onDisk = fileBody("fa-2", "430000");
        const check = await fileStore.checkDisk(FAKE_ENGINE);
        expect(check.kind).toBe("changed");
        if (check.kind !== "changed") return;
        expect(check.file.revision).toBe("fa-2");
        expect(check.file.scenario.lines[0].amount.quantity.m).toBe(430000n);
    });

    it("adopts nothing, so a save of the OLD edits is refused rather than overwriting the new file", async () => {
        onDisk = fileBody("fa-2", "430000");
        await fileStore.checkDisk(FAKE_ENGINE);

        const saved = await fileStore.save(FAKE_ENGINE, emptyScenario());
        expect(saved.ok).toBe(false);
        expect(puts).toEqual([expect.objectContaining({revision: "fa-1"})]);
        expect(onDisk.revision).toBe("fa-2");
    });

    it("once the caller adopts the change, the next save carries the NEW revision", async () => {
        onDisk = fileBody("fa-2", "430000");
        const check = await fileStore.checkDisk(FAKE_ENGINE);
        if (check.kind !== "changed") throw new Error("expected a change");
        fileStore.adopted(check.file);

        expect((await fileStore.save(FAKE_ENGINE, emptyScenario())).ok).toBe(true);
        expect(puts).toEqual([expect.objectContaining({revision: "fa-2"})]);
    });

    it("drops an answer a save overtook, which would otherwise report the tab's own write as somebody else's", async () => {
        let release = (): void => {};
        gate = new Promise((resolve) => (release = resolve));
        const checking = fileStore.checkDisk(FAKE_ENGINE);
        // The file moves under the check, then OUR save lands and moves the revision.
        onDisk = fileBody("fa-1", "420000");
        gate = null;
        expect((await fileStore.save(FAKE_ENGINE, emptyScenario())).ok).toBe(true);
        onDisk = fileBody("fa-old-read", "999900");
        release();
        expect(await checking).toEqual({kind: "skipped"});
    });

    it("runs one check at a time, so a poll tick and a focus event do not both read the file", async () => {
        let release = (): void => {};
        gate = new Promise((resolve) => (release = resolve));
        const first = fileStore.checkDisk(FAKE_ENGINE);
        expect(await fileStore.checkDisk(FAKE_ENGINE)).toEqual({kind: "skipped"});
        release();
        expect(await first).toEqual({kind: "unchanged"});
    });

    it("says why when the file can no longer be read", async () => {
        vi.stubGlobal("fetch", async () => new Response('"projection-plan.journal" cannot be opened as a projection: line 2', {status: 400}));
        const check = await fileStore.checkDisk(FAKE_ENGINE);
        expect(check.kind).toBe("failed");
        if (check.kind === "failed") expect(check.failure.message).toContain("cannot be opened");
    });

    it("has nothing to check when the scenario on screen came from no file", async () => {
        fileStore.forget();
        expect(await fileStore.checkDisk(FAKE_ENGINE)).toEqual({kind: "skipped"});
    });
});

describe("COMPONENT fileStore.setDefault — the star, with unsaved edits", () => {
    /** The engine's answer to a star that rewrote the file from `before` to `after`. */
    const changed = (before: string, after: string) => () => {
        marked = true;
        onDisk = {...onDisk, revision: after};
        return Response.json({changed: [{id: ID, before, after, isDefault: true}]});
    };

    it("moves the held revision forward when the engine changed exactly the bytes held, so the next save lands", async () => {
        const scenario = emptyScenario();
        defaultAnswer = changed("fa-1", "fa-1-starred");
        expect(await fileStore.setDefault(FAKE_ENGINE, ID)).toEqual({ok: true});
        expect(fileStore.currentIsDefault).toBe(true);

        // The next save carries the star's revision, and the engine accepts it.
        expect((await fileStore.save(FAKE_ENGINE, scenario)).ok).toBe(true);
        expect(puts).toEqual([expect.objectContaining({revision: "fa-1-starred"})]);
    });

    it("keeps a stale revision when the file changed some other way first", async () => {
        // Another program rewrote the file after this tab read it, and the
        // star then rewrote THAT.
        onDisk = fileBody("fa-somebody-else", "430000");
        defaultAnswer = changed("fa-somebody-else", "fa-starred");
        await fileStore.setDefault(FAKE_ENGINE, ID);
        expect((await fileStore.save(FAKE_ENGINE, emptyScenario())).ok).toBe(false);
        expect(puts).toEqual([expect.objectContaining({revision: "fa-1"})]);
    });

    it("skips the disk check while a star is in flight, and drops one it overtook", async () => {
        let release = (): void => {};
        defaultGate = new Promise((resolve) => (release = resolve));
        defaultAnswer = changed("fa-1", "fa-1-starred");
        const starring = fileStore.setDefault(FAKE_ENGINE, ID);
        expect(fileStore.settingDefault).toBe(true);
        expect(await fileStore.checkDisk(FAKE_ENGINE)).toEqual({kind: "skipped"});
        release();
        await starring;
        expect(fileStore.settingDefault).toBe(false);
    });

    it("re-reads the listing after a failure, because a partial failure changed files", async () => {
        await fileStore.reloadIndex(FAKE_ENGINE);
        const before = indexReads;
        defaultAnswer = new Response("Removed the default mark from …, but could not mark …", {status: 409});
        const outcome = await fileStore.setDefault(FAKE_ENGINE, ID);
        expect(outcome.ok).toBe(false);
        if (!outcome.ok) expect(outcome.failure.kind).toBe("conflict");
        await vi.waitFor(() => expect(indexReads).toBe(before + 1));
    });

    it("marks the listing's copy at once, before the re-read lands", async () => {
        await fileStore.reloadIndex(FAKE_ENGINE);
        expect(fileStore.currentIsDefault).toBe(false);
        // The background re-read hangs, so what is asserted is the patch.
        let release = (): void => {};
        indexGate = new Promise((resolve) => (release = resolve));
        defaultAnswer = changed("fa-1", "fa-1-starred");
        await fileStore.setDefault(FAKE_ENGINE, ID);
        expect(fileStore.index.value?.files[0].isDefault).toBe(true);
        expect(fileStore.currentIsDefault).toBe(true);
        release();
    });
});
