// The banner over the books a failed re-read left on screen, driven through the
// real journal store and a stubbed engine.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {editing} from "#lib/stores/editing.svelte.js";
import {journal} from "#lib/stores/journal.svelte.js";
import {settings} from "#lib/stores/settings.svelte.js";
import {journalInfoBody} from "#lib/testing/fakeEngine.js";
import ReloadErrorNotice from "./ReloadErrorNotice.svelte";

let reloadError: unknown;

/** One poll of `/api/journal`. */
async function poll(problem?: unknown): Promise<void> {
    reloadError = problem;
    await journal.refresh({force: true});
    await tick();
}

const PROBLEM = {message: "malformed amount: 10x00.00", file: "2026/main.journal", line: 7};

beforeEach(async () => {
    vi.stubGlobal("fetch", (input: RequestInfo | URL) => {
        const body = String(input).endsWith("/version") ? "1.52" : {...(journalInfoBody({}) as object), reloadError};
        return Promise.resolve(new Response(JSON.stringify(body), {status: 200, headers: {"Content-Type": "application/json"}}));
    });
    await settings.setServerUrl("http://engine");
    await poll();
});

afterEach(async () => {
    await poll();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
});

describe("COMPONENT ReloadErrorNotice", () => {
    it("says what is wrong and where, and goes once the journal reads again", async () => {
        render(ReloadErrorNotice);
        expect(screen.queryByRole("alert")).toBeNull();

        await poll(PROBLEM);
        const banner = screen.getByRole("alert");
        expect(banner.textContent).toContain("Your journal changed, but it couldn't be read.");
        expect(banner.textContent).toContain("2026/main.journal, line 7:");
        expect(banner.textContent).toContain("malformed amount: 10x00.00");

        const probe = vi.spyOn(editing, "probe").mockResolvedValue();
        await poll();
        expect(screen.queryByRole("alert")).toBeNull();
        expect(probe).toHaveBeenCalledTimes(1);
    });

    it("shows a problem that names no file", async () => {
        render(ReloadErrorNotice);
        await poll({message: "file not found"});
        expect(screen.getByRole("alert").textContent).toContain("file not found");
        expect(screen.getByRole("alert").textContent).not.toContain("line");
    });

    it("stays dismissed for that problem only", async () => {
        render(ReloadErrorNotice);
        await poll(PROBLEM);
        const dismiss = screen.getByRole("button", {name: "Dismiss"});
        expect(dismiss.tabIndex).toBe(0);
        await fireEvent.click(dismiss);
        expect(screen.queryByRole("alert")).toBeNull();
        await poll({...PROBLEM});
        expect(screen.queryByRole("alert")).toBeNull();

        await poll({...PROBLEM, line: 9});
        expect(screen.getByRole("alert").textContent).toContain("line 9");
    });
});
