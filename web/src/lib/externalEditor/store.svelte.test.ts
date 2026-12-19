// Ledgeline's external editor: asked only of its own engine, and an open
// that says what it did — a brief "Opened … at line N", or the engine's reason
// as an error that stays until dismissed.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {connectFakeEngine} from "#lib/testing/fakeEngine.js";
import EditorNotice from "./EditorNotice.svelte";
import {editor, editorNotice, OPENED_NOTICE_MS, openInEditor} from "./store.svelte.js";

const AVAILABLE = {supported: true, enabled: true, available: true, program: "/usr/bin/nvim", problem: null};

let opens: unknown[] = [];

/** The engine answers the editor's two routes with `status` and `open`. */
function serve(status: Response | (() => Response), open: () => Response): void {
    vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) => {
        const path = new URL(String(input)).pathname;
        if (path === "/api/external-editor") return Promise.resolve(typeof status === "function" ? status() : status);
        if (path === "/api/external-editor/open" && init?.method === "POST") {
            opens.push(JSON.parse(String(init.body)));
            return Promise.resolve(open());
        }
        return Promise.resolve(new Response("no route", {status: 404}));
    });
}

const embedded = window as {__LEDGELINE_EMBEDDED__?: boolean};

beforeEach(async () => {
    await connectFakeEngine();
    opens = [];
    embedded.__LEDGELINE_EMBEDDED__ = true;
});
afterEach(() => {
    Reflect.deleteProperty(embedded, "__LEDGELINE_EMBEDDED__");
    editorNotice.dismiss();
    editor.status = null;
    vi.useRealTimers();
    vi.unstubAllGlobals();
});

describe("COMPONENT external editor store", () => {
    it("reads the status from the app's own engine", async () => {
        serve(
            () => Response.json(AVAILABLE),
            () => Response.json({file: "x", line: 1})
        );
        await editor.refresh();
        expect(editor.available).toBe(true);
        expect(editor.supported).toBe(true);
    });

    it("never asks a page that isn't Ledgeline's own engine", async () => {
        Reflect.deleteProperty(embedded, "__LEDGELINE_EMBEDDED__");
        const fetch = vi.fn(() => Promise.resolve(Response.json(AVAILABLE)));
        vi.stubGlobal("fetch", fetch);
        await editor.refresh();
        expect(fetch).not.toHaveBeenCalled();
        expect(editor.status).toBeNull();
    });

    it("counts an engine without the route as one that can't launch", async () => {
        serve(new Response("not found", {status: 404}), () => Response.json({}));
        vi.spyOn(console, "warn").mockImplementation(() => {});
        await editor.refresh();
        expect(editor.supported).toBe(false);
        expect(editor.available).toBe(false);
    });

    it("says what it opened, briefly", async () => {
        vi.useFakeTimers({shouldAdvanceTime: true});
        serve(Response.json(AVAILABLE), () => Response.json({file: "2026/budget.journal", line: 14}));
        render(EditorNotice);
        await openInEditor({journalId: "budget.journal", line: 14});
        expect(opens).toEqual([{journalId: "budget.journal", line: 14}]);
        expect(editorNotice.current).toEqual({tone: "info", text: "Opened 2026/budget.journal at line 14."});
        expect((await screen.findByTestId("external-editor-notice")).textContent).toContain("Opened 2026/budget.journal at line 14.");
        vi.advanceTimersByTime(OPENED_NOTICE_MS);
        expect(editorNotice.current).toBeNull();
    });

    it("shows the engine's reason when it refuses, until dismissed", async () => {
        vi.useFakeTimers({shouldAdvanceTime: true});
        serve(Response.json(AVAILABLE), () => Response.json({error: "Can't find `neovide`: give its full path."}, {status: 409}));
        render(EditorNotice);
        await openInEditor({transaction: 2});
        expect(editorNotice.current).toEqual({tone: "error", text: "Can't find `neovide`: give its full path."});
        vi.advanceTimersByTime(OPENED_NOTICE_MS * 3);
        const notice = await screen.findByTestId("external-editor-notice");
        expect(notice.querySelector('[role="alert"]')?.textContent).toContain("Can't find `neovide`");
        await fireEvent.click(screen.getByRole("button", {name: "Dismiss"}));
        expect(editorNotice.current).toBeNull();
        expect(screen.queryByTestId("external-editor-notice")).toBeNull();
    });
});
