// Filling in what entries imported before are missing, from an export and from
// a bank statement: offered, listed, sent only when it is wanted.
//
// Every test uses its own stage id: the store reads a stage once.

import {fireEvent, render, screen, within} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {settings} from "#lib/stores/settings.svelte.js";
import {bookArrival, bookCommit, bookEngine, bookFill, bookPreview, bookSource, type Asked} from "#lib/testing/bookFixture.js";
import {FAKE_ENGINE} from "#lib/testing/fakeEngine.js";
import {qbJournalStore} from "../qbJournalStore.svelte";
import QbJournalPanel from "./QbJournalPanel.svelte";

vi.mock("$app/navigation", () => ({goto: vi.fn()}));

afterEach(() => vi.unstubAllGlobals());

const NOTHING_NEW = {idMatches: {new: 0, unchanged: 9, conflicting: [], conflictingTotal: 0}, sources: [bookSource("Garden")]};
const entry = (index: number, over: Record<string, unknown> = {}): Record<string, unknown> => ({
    index,
    date: "2024-02-03",
    description: `Payee ${index}`,
    added: [{kind: "note", text: `note ${index}`, account: null}],
    kept: [],
    editable: true,
    ...over,
});

/** A new entry that looks like one held. */
const alike = (id: string): Record<string, unknown> => ({
    id,
    date: "2024-02-03",
    description: "MARKET",
    amount: "$-12.00",
    account: "assets:bank",
    existing: {index: 4, date: "2024-02-02", description: "Corner Market", amount: "$-12.00"},
    same: ["amount"],
    leftOut: true,
});

async function mount(stageId: string, over: Record<string, unknown>, more: Record<string, unknown> = {}, commit?: Record<string, unknown>): Promise<Asked[]> {
    const engine = bookEngine({preview: bookPreview(stageId, over), commit}, {"/version": "1.52", ...more});
    vi.stubGlobal("fetch", engine.fetch);
    if (settings.serverUrl === null) await settings.setServerUrl(FAKE_ENGINE);
    render(QbJournalPanel, {props: {stageId, format: "qif", filename: "Household.qif", accountNames: []}});
    await vi.waitFor(() => expect(screen.getByTestId("qb-journal-panel")).toBeTruthy());
    await tick();
    return engine.asked;
}

const text = (id: string): string => screen.getByTestId(id).textContent?.replace(/\s+/g, " ").trim() ?? "";
const sent = (asked: readonly Asked[], end: string): Record<string, unknown>[] => asked.filter(({path}) => path.endsWith(end)).map(({body}) => body);

describe("COMPONENT FillDetails, on a whole-book export", () => {
    it("is not there when nothing is missing", async () => {
        await mount("fill-none", {...NOTHING_NEW, fill: bookFill({entries: 0, notes: 0})});
        expect(screen.queryByTestId("fill")).toBeNull();
        expect(text("qb-commit")).toBe("Import");
    });

    it("is an offer beside new entries: nothing is filled in unless it is asked for", async () => {
        const asked = await mount("fill-offer", {fill: bookFill(), arrival: bookArrival({missingTotal: 1, missingEarlier: 1})});
        expect(screen.getByTestId<HTMLInputElement>("fill-details").checked).toBe(false);
        expect(text("fill-offer")).toContain("missing 1 note that this file has");
        expect(text("arrival-earlier")).toContain('"Fill in missing details" can add');
        expect(text("qb-commit")).toBe("Import");

        await fireEvent.click(screen.getByTestId("qb-commit"));
        await screen.findByTestId("qb-result");
        expect(sent(asked, "/commit")[0]).not.toHaveProperty("fillDetails");
        expect(screen.queryByTestId("qb-filled")).toBeNull();
    });

    it("fills in with the import once it is ticked", async () => {
        const filled = bookFill({kept: 1});
        const asked = await mount("fill-with", {fill: bookFill({kept: 1})}, {}, bookCommit({filled}));
        await fireEvent.click(screen.getByTestId("fill-details"));
        expect(text("qb-commit")).toBe("Import and fill in");
        expect(text("qb-import-note")).toContain("until you press Import and fill in");
        await fireEvent.click(screen.getByTestId("qb-commit"));
        await screen.findByTestId("qb-result");
        expect(sent(asked, "/commit")[0]).toMatchObject({fillDetails: true});
        expect(text("qb-filled")).toContain("Filled in 1 note in 1 entry you had already.");
        expect(text("qb-filled")).toContain("Yours stays.");
    });

    it("is what Import does when the file has nothing new, and says so", async () => {
        const commit = bookCommit({imported: 0, filled: bookFill()});
        const asked = await mount("fill-only", {...NOTHING_NEW, fill: bookFill()}, {}, commit);
        expect(screen.getByTestId<HTMLInputElement>("fill-details").checked).toBe(true);
        expect(text("qb-commit")).toBe("Fill in");
        await fireEvent.click(screen.getByTestId("qb-commit"));
        await screen.findByTestId("qb-result");
        expect(sent(asked, "/commit")[0]).toMatchObject({fillDetails: true});
        expect(text("qb-imported")).toBe("Missing details filled in");
        // The entries have changed: the preview is read again.
        await vi.waitFor(() => expect(sent(asked, "/preview")).toHaveLength(2));
    });

    it("is on too when every new entry is probably one held already", async () => {
        const idMatches = {new: 2, unchanged: 9, conflicting: [], conflictingTotal: 0};
        await mount("fill-same", {...NOTHING_NEW, idMatches, similar: 2, fill: bookFill()}, {"/similar": {total: 2, entries: [alike("a"), alike("b")]}});
        expect(text("qb-commit")).toBe("Fill in");
    });

    it("stays on when a corrected record becomes the one new entry", async () => {
        const problem = {id: "a-1", line: 40, account: "Everyday", text: "Dsomeday", reason: "no date", fix: "date", amount: null, reconciled: false};
        const over = {...NOTHING_NEW, fill: bookFill(), problemCount: 1, problems: [problem]};
        const held = {preview: bookPreview("fill-stays", over)};
        const engine = bookEngine(held, {"/version": "1.52"});
        vi.stubGlobal("fetch", engine.fetch);
        render(QbJournalPanel, {props: {stageId: "fill-stays", format: "qif", filename: "Household.qif", accountNames: []}});
        await screen.findByTestId("fill-details");
        held.preview = {...held.preview, idMatches: {new: 1, unchanged: 9, conflicting: [], conflictingTotal: 0}};
        qbJournalStore.fix(settings.serverUrl ?? "", "fill-stays", {id: "a-1", date: "2024-02-03"});
        await vi.waitFor(() => expect(text("qb-commit")).toBe("Import and fill in"));
    });

    it("can be turned off there too", async () => {
        const asked = await mount("fill-off", {...NOTHING_NEW, fill: bookFill()}, {}, bookCommit({imported: 0}));
        await fireEvent.click(screen.getByTestId("fill-details"));
        expect(text("qb-commit")).toBe("Import");
        await fireEvent.click(screen.getByTestId("qb-commit"));
        await screen.findByTestId("qb-result");
        expect(sent(asked, "/commit")[0]).not.toHaveProperty("fillDetails");
        expect(text("qb-imported")).toBe("There was nothing new to import");
    });

    it("doesn't list what an account gains among what isn't added", async () => {
        const accounts = [{account: "expenses:Garden", note: "Beds and seeds", tags: []}];
        const page = {total: 1, entries: [entry(1, {kept: [{kind: "note", text: "other", account: null}]})], accounts};
        await mount("fill-kept-accounts", {...NOTHING_NEW, fill: bookFill({accounts: 1, kept: 1})}, {"/details": page});
        await fireEvent.click(screen.getByTestId("fill-left"));
        const list = await screen.findByTestId("fill-kept");
        expect(within(list).getAllByTestId("fill-entry")).toHaveLength(1);
        expect(within(list).queryByTestId("fill-account")).toBeNull();
    });

    it("lists what changes, a page at a time, and what doesn't", async () => {
        const page = {total: 3, entries: [entry(1), entry(2)], accounts: [{account: "expenses:Garden", note: "Beds and seeds", tags: ["tax: Schedule C"]}]};
        const asked = await mount("fill-list", {...NOTHING_NEW, fill: bookFill({entries: 3, notes: 3, accounts: 1, marked: 2, kept: 1})}, {"/details": page});
        expect(sent(asked, "/details")).toHaveLength(0);

        await fireEvent.click(screen.getByTestId("fill-show"));
        const list = await screen.findByTestId("fill-added");
        expect(within(list).getAllByTestId("fill-entry")).toHaveLength(2);
        expect(list.textContent).toContain("Note: note 1");
        expect(within(list).getByTestId("fill-account").textContent).toContain("Tag: tax: Schedule C");
        expect(text("fill")).toContain("2 lines would also be marked reconciled");

        await fireEvent.click(screen.getByTestId("fill-more-added"));
        await vi.waitFor(() => expect(sent(asked, "/details")).toHaveLength(2));
        expect(sent(asked, "/details")[1]).toMatchObject({offset: 2});
        expect(sent(asked, "/details")[1]).not.toHaveProperty("kept");

        await fireEvent.click(screen.getByTestId("fill-left"));
        await screen.findByTestId("fill-kept");
        expect(sent(asked, "/details").at(-1)).toMatchObject({kept: true, offset: 0});
    });

    it("says so when the list can't be read, and tries again", async () => {
        await mount("fill-failed", {...NOTHING_NEW, fill: bookFill()}, {"/details": new Response("no", {status: 500})});
        await fireEvent.click(screen.getByTestId("fill-show"));
        await vi.waitFor(() => expect(screen.getByRole("button", {name: "Try again"})).toBeTruthy());
    });

    it("shows what the marks become only when they are filled in", async () => {
        const mark = (message: string): Record<string, unknown> => ({account: "assets:bank", sources: ["Everyday"], through: null, balance: null, message});
        await mount("fill-marks", {
            fill: bookFill({entries: 0, notes: 0, marked: 2, reconciled: [mark("2 entries would be marked reconciled.")]}),
            reconciled: [mark("2 entries stay unmarked.")],
            sources: [bookSource("Everyday", {role: "account", kind: "bank", group: "accounts", account: "assets:bank"})],
        });
        expect(document.body.textContent).toContain("2 entries stay unmarked.");
        await fireEvent.click(screen.getByTestId("fill-details"));
        expect(document.body.textContent).toContain("2 entries would be marked reconciled.");
        expect(document.body.textContent).not.toContain("2 entries stay unmarked.");
    });
});
