// The report chooser: Enter while the search for what was typed is still out.
import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {deferred, type Deferred} from "#ui/testing/deferred.js";
import {mbrSearch, type SearchHit} from "#lib/api.js";
import {app} from "#lib/app.svelte.js";
import type {ReportSummary} from "#lib/types.js";
import Chooser from "./Chooser.svelte";

vi.mock("#lib/api.js", async (importOriginal) => ({...(await importOriginal<typeof import("#lib/api.js")>()), mbrSearch: vi.fn()}));

const report = (path: string, title: string): ReportSummary =>
    ({path, title, url: `/${path.replace(".md", "")}/`, view: "document"}) as unknown as ReportSummary;
const hit = (path: string, title: string): SearchHit => ({url_path: `/${path.replace(".md", "")}/`, title, snippet: null, score: 1});

let search: Deferred<SearchHit[]>;
beforeEach(() => {
    vi.useFakeTimers();
    search = deferred();
    vi.mocked(mbrSearch).mockReset().mockReturnValue(search.promise);
    app.folder = {
        open: true,
        root: "/books",
        reports: [report("money.md", "Money"), report("health.md", "Health")],
        problems: [],
    } as unknown as typeof app.folder;
    app.recents = ["money.md"];
    app.chooserOpen = true;
    vi.spyOn(app, "open").mockImplementation(() => {});
});
afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
    keymap.reset();
    app.folder = null;
    app.recents = [];
    app.chooserOpen = false;
});

async function type(value: string): Promise<HTMLElement> {
    const field = screen.getByLabelText("Search");
    await fireEvent.input(field, {target: {value}});
    return field;
}
const settle = async (): Promise<void> => {
    await vi.advanceTimersByTimeAsync(200);
    await tick();
};

describe("the report chooser", () => {
    it("Enter before the search answers opens its first hit, not the row from before", async () => {
        render(Chooser);
        await fireEvent.keyDown(await type("health"), {key: "Enter"});
        expect(app.open).not.toHaveBeenCalled();
        await settle();
        search.resolve([hit("health.md", "Health")]);
        await settle();
        expect(app.open).toHaveBeenCalledExactlyOnceWith("health.md");
        expect(app.chooserOpen).toBe(false);
    });

    it("typing on after Enter keeps the chooser open", async () => {
        render(Chooser);
        await fireEvent.keyDown(await type("hea"), {key: "Enter"});
        await type("health");
        await settle();
        search.resolve([hit("health.md", "Health")]);
        await settle();
        expect(app.open).not.toHaveBeenCalled();
        await fireEvent.keyDown(screen.getByLabelText("Search"), {key: "Enter"});
        expect(app.open).toHaveBeenCalledWith("health.md");
    });

    it("opens nothing when the search fails", async () => {
        render(Chooser);
        await fireEvent.keyDown(await type("health"), {key: "Enter"});
        await settle();
        search.reject(new Error("no index"));
        await settle();
        expect(app.open).not.toHaveBeenCalled();
        expect(screen.getByRole("alert").textContent).toContain("no index");
    });
});
