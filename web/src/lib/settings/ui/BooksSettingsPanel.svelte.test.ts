// Settings → Books with protected books open: Erase leftover copies asks first,
// then says what happened. Without them the accrual panel is all there is.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {connectFakeEngine, FAKE_ENGINE} from "#lib/testing/fakeEngine.js";
import {settings} from "#lib/stores/settings.svelte.js";
import BooksSettingsPanel from "./BooksSettingsPanel.svelte";

const lockedBooks = vi.hoisted(() => ({canLock: true}));
vi.mock("#lib/lockedBooks.js", () => ({lockedBooks}));

let asked: string[] = [];
let answer: () => Response;

beforeEach(async () => {
    lockedBooks.canLock = true;
    asked = [];
    answer = () => Response.json({erased: true});
    await connectFakeEngine();
    vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        if (!url.endsWith("/api/books/erase-leftovers")) return Promise.resolve(new Response("", {status: 404}));
        asked.push(`${init?.method} ${url}`);
        return Promise.resolve(answer());
    });
});
afterEach(() => vi.unstubAllGlobals());

const ask = (): Promise<unknown> => fireEvent.click(screen.getByTestId("erase-leftovers-ask"));
const go = (): Promise<unknown> => fireEvent.click(screen.getByTestId("erase-leftovers-go"));

describe("COMPONENT BooksSettingsPanel", () => {
    it("offers nothing to erase for ordinary books", () => {
        lockedBooks.canLock = false;
        render(BooksSettingsPanel);
        expect(screen.queryByTestId("erase-leftovers")).toBeNull();
        expect(screen.getByTestId("settings-books")).toBeDefined();
    });

    it("shows only the erase section while the accrual helpers are off", () => {
        render(BooksSettingsPanel);
        expect(screen.getByTestId("erase-leftovers")).toBeDefined();
        expect(screen.queryByTestId("settings-books")).toBeNull();
    });

    it("says what is lost before it erases anything, and Cancel erases nothing", async () => {
        render(BooksSettingsPanel);
        await ask();
        expect(screen.getByRole("alert").textContent).toContain("You won't be able to undo older assistant changes");
        await fireEvent.click(screen.getByRole("button", {name: "Cancel"}));
        expect(screen.queryByRole("alert")).toBeNull();
        expect(asked).toEqual([]);
    });

    it("erases once confirmed, and says so", async () => {
        render(BooksSettingsPanel);
        await ask();
        await go();
        expect((await screen.findByRole("status")).textContent).toBe("The leftover copies are erased.");
        expect(asked).toEqual([`POST ${settings.serverUrl ?? FAKE_ENGINE}/api/books/erase-leftovers`]);
    });

    it("says when there was nothing", async () => {
        answer = () => Response.json({erased: false});
        render(BooksSettingsPanel);
        await ask();
        await go();
        expect((await screen.findByRole("status")).textContent).toBe("There were no leftover copies.");
    });

    it("shows why it didn't work, and can be asked again", async () => {
        answer = () => new Response("An import is being saved.", {status: 409});
        render(BooksSettingsPanel);
        await ask();
        await go();
        expect((await screen.findByTestId("erase-leftovers-failure")).textContent).toContain("An import is being saved.");
        expect(screen.getByTestId("erase-leftovers-ask")).toBeDefined();
    });
});
