import {describe, expect, it, vi} from "vitest";
import {decodeAnswer, decodeStatus, lockedBooksApi, NO_LOCKED_BOOKS, room, whatToClose, whyBusy} from "./lockedBooks.js";
import {holdUnsaved, unsavedNow} from "./unsaved.js";

const LOCKED = {state: "locked", name: "Our Books", hasPassword: true, candidates: [], canGoBack: false, canOpenOther: true, cloud: "iCloud", left: null};

const answering = (status: number, body: unknown) => vi.fn<typeof fetch>(() => Promise.resolve(new Response(JSON.stringify(body), {status})));

describe("UNIT the wire", () => {
    it("reads a status, and treats what is missing as not so", () => {
        expect(decodeStatus(LOCKED)).toEqual({...NO_LOCKED_BOOKS, state: "locked", name: "Our Books", hasPassword: true, canOpenOther: true, cloud: "iCloud"});
        expect(decodeStatus({...LOCKED, openElsewhere: true})?.openElsewhere).toBe(true);
        expect(decodeStatus({state: "something new"})).toBeNull();
        expect(decodeStatus("no")).toBeNull();
    });

    it("reads each sort of answer", () => {
        expect(decodeAnswer({result: "wrongPassword", status: LOCKED})?.outcome).toEqual({result: "wrongPassword"});
        expect(decodeAnswer({result: "busy", holders: [{program: "Excel", files: ["march.xlsx"]}], status: LOCKED})?.outcome).toEqual({
            result: "busy",
            holders: [{program: "Excel", files: ["march.xlsx"]}],
        });
        expect(decodeAnswer({result: "failed", message: "Why", status: LOCKED})?.outcome).toEqual({result: "failed", message: "Why", detail: null});
        expect(decodeAnswer({result: "failed", message: "Why", detail: "macOS said: no", status: LOCKED})?.outcome).toMatchObject({detail: "macOS said: no"});
        expect(decodeAnswer({result: "inUse", status: {...LOCKED, state: "inUse"}})).toMatchObject({outcome: {result: "inUse"}, status: {state: "inUse"}});
        expect(decodeAnswer({result: "ok"})).toBeNull();
    });

    it("has ordinary books in an engine without the routes", async () => {
        expect(await lockedBooksApi("", answering(404, {})).status()).toEqual(NO_LOCKED_BOOKS);
    });

    it("sends the password in the body alone, and leaves it out of an error", async () => {
        const fetcher = answering(500, {error: "no"});
        const failed = await lockedBooksApi("http://127.0.0.1:1", fetcher)
            .unlock("four unrelated words")
            .catch((error: unknown) => error);
        const [url, init] = fetcher.mock.calls[0];
        expect(url).toBe("http://127.0.0.1:1/api/locked-books/unlock");
        expect(init?.body).toBe('{"password":"four unrelated words"}');
        expect(JSON.stringify([url, init?.headers])).not.toContain("unrelated");
        expect(String(failed)).toBe("Error: The app couldn't do that (500). Try again.");
    });
});

describe("UNIT the sentences", () => {
    it("names what keeps the books open", () => {
        const excel = {program: "Excel", files: ["march.xlsx"]};
        expect(whyBusy([excel])).toEqual(["Excel still has march.xlsx open."]);
        expect(whatToClose([excel])).toBe("Close it and try again.");
        expect(whyBusy([{program: "Vim", files: ["a", "b", "c"]}])).toEqual(["Vim still has a, b and c open."]);
        expect(whyBusy([{program: "Vim", files: ["a", "b", "c", "d"]}])).toEqual(["Vim still has a, b and 2 more open."]);
        expect(whyBusy([{program: "Ledgeline Invoicer", files: []}])).toEqual(["Ledgeline Invoicer still has these books open."]);
        expect(whyBusy([])).toEqual(["Another program still has a file in these books open."]);
        expect(whatToClose([excel, {program: "Vim", files: []}])).toBe("Close them and try again.");
    });

    it("counts room as Finder does", () => {
        expect(room(8_400_000)).toBe("8 MB");
        expect(room(12)).toBe("less than 1 MB");
    });
});

describe("UNIT unsaved edits", () => {
    it("lists the dirty ones that are still on screen", () => {
        let dirty = false;
        const release = holdUnsaved({what: "the invoice", dirty: () => dirty});
        expect(unsavedNow()).toEqual([]);
        dirty = true;
        expect(unsavedNow().map((edit) => edit.what)).toEqual(["the invoice"]);
        release();
        expect(unsavedNow()).toEqual([]);
    });
});
