// "Edit markdown" (`E`) and the widget's Edit with no block: the external
// editor when it is available, with the focused block's id for its line;
// the built-in source view when it is off, and after a failed open.
import {render} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import type {ExternalEditorStatus} from "#ui/externalEditor/externalEditor.js";
import {app} from "#lib/app.svelte.js";
import * as editorApi from "#lib/editor/api.js";
import {editor} from "#lib/editor/editor.svelte.js";
import {externalEditor} from "#lib/externalEditor.svelte.js";
import {resetActions, runAction} from "#lib/keys/registry.svelte.js";
import type {ReportDetail} from "#lib/types.js";
import EditorOverlays from "#lib/components/editor/EditorOverlays.svelte";

vi.mock("#lib/editor/api.js", async (importOriginal) => ({
    ...(await importOriginal<typeof import("#lib/editor/api.js")>()),
    fetchSource: vi.fn(),
}));

const ON: ExternalEditorStatus = {supported: true, enabled: true, available: true, program: "/usr/bin/nvim", problem: null};
const OFF: ExternalEditorStatus = {...ON, enabled: false, available: false};

const detail = {
    path: "q4.md",
    title: "Q4",
    url: "/q4.md",
    view: "document",
    defaultView: "document",
    journals: [],
    outside: [],
    blocks: [{id: "lr-2", ordinal: 0, title: "Two", command: "hledger bal", native: false}],
    warnings: [],
    problems: [],
} as unknown as ReportDetail;

/** The engine's answer to the open, and what it was asked. */
let answer: () => Response;
const fetchMock = vi.fn<(url: string, init?: RequestInit) => Promise<Response>>(() => Promise.resolve(answer()));
const json = (status: number, body: unknown): Response => new Response(JSON.stringify(body), {status, headers: {"Content-Type": "application/json"}});
const sent = (): unknown => JSON.parse(String(fetchMock.mock.calls.at(-1)?.[1]?.body));

async function settle(): Promise<void> {
    for (let i = 0; i < 10; i++) await tick();
}

beforeEach(() => {
    vi.stubGlobal("fetch", fetchMock);
    fetchMock.mockClear();
    answer = () => json(200, {file: "reports/q4.md", line: 12});
    vi.mocked(editorApi.fetchSource)
        .mockReset()
        .mockResolvedValue({text: "# Q4\n", revision: "rev-1"} as Awaited<ReturnType<typeof editorApi.fetchSource>>);
    app.path = "q4.md";
    app.detail = detail;
    app.focusedBlock = null;
    app.notice = null;
    editor.sourceView = null;
    externalEditor.status = ON;
    render(EditorOverlays);
});
afterEach(() => {
    resetActions();
    vi.unstubAllGlobals();
    app.detail = null;
    app.path = null;
    externalEditor.status = null;
});

describe("Edit markdown", () => {
    it("opens the built-in source view while the external editor is off", async () => {
        externalEditor.status = OFF;
        runAction("edit-source");
        await settle();
        expect(fetchMock).not.toHaveBeenCalled();
        expect(editor.sourceView?.path).toBe("q4.md");
    });

    it("opens the report in the external editor at the focused block", async () => {
        app.focusedBlock = "lr-2";
        runAction("edit-source");
        await settle();
        expect(fetchMock.mock.calls.at(-1)?.[0]).toBe("/api/external-editor/open");
        expect(sent()).toEqual({path: "q4.md", block: "lr-2"});
        expect(app.notice).toEqual({kind: "info", text: "Opened reports/q4.md at line 12 in your editor."});
        expect(editor.sourceView).toBeNull();
    });

    it("sends no block when none is focused", async () => {
        runAction("edit-source");
        await settle();
        expect(sent()).toEqual({path: "q4.md", block: null});
    });

    it("says why it didn't open and falls back to the source view", async () => {
        answer = () => json(500, {error: "Couldn't start /usr/bin/nvim: permission denied"});
        runAction("edit-source");
        await settle();
        expect(app.notice).toEqual({kind: "error", text: "Couldn't start /usr/bin/nvim: permission denied"});
        expect(editor.sourceView?.path).toBe("q4.md");
    });

    it("follows the widget's Edit with no block too", async () => {
        app.editHook?.(null);
        await settle();
        expect(sent()).toEqual({path: "q4.md", block: null});
        expect(editor.sourceView).toBeNull();
    });
});
