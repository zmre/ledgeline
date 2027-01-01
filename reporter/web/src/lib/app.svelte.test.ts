// The app's late replies and leftover requests: an old render never fills the sheet, `y` never copies
// a closed sheet's block, and a focus or edit request waits only for its own
// report.
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import * as api from "./api.js";
import {ReporterApp} from "./app.svelte.js";
import type {BlockResult, ReportDetail} from "./types.js";

vi.mock("./api.js", async (importOriginal) => ({
    ...(await importOriginal<typeof import("./api.js")>()),
    ensureSession: vi.fn(async () => {}),
    fetchReport: vi.fn(),
    exportPdf: vi.fn(),
    exportWorkbook: vi.fn(),
    renderBlock: vi.fn(),
    setView: vi.fn(),
}));

interface Deferred<T> {
    promise: Promise<T>;
    resolve: (value: T) => void;
}

function deferred<T>(): Deferred<T> {
    let resolve!: (value: T) => void;
    const promise = new Promise<T>((r) => (resolve = r));
    return {promise, resolve};
}

const result = (id: string, command: string): BlockResult =>
    ({id, ordinal: 0, generation: id, svg: null, html: null, alt: "", table: null, grid: null, command, native: false}) as unknown as BlockResult;

const detail = (path: string): ReportDetail => ({
    path,
    title: path,
    url: `/${path}`,
    view: "document",
    defaultView: "document",
    journals: [],
    outside: [],
    blocks: [{id: "lr-1", ordinal: 0, title: "One", command: "hledger bal", native: false}] as unknown as ReportDetail["blocks"],
    warnings: [],
    problems: [],
});

let app: ReporterApp;
beforeEach(() => {
    vi.mocked(api.renderBlock).mockReset();
    vi.mocked(api.fetchReport).mockReset();
    app = new ReporterApp();
    app.path = "a.md";
});
afterEach(() => vi.useRealTimers());

describe("the expand sheet", () => {
    it("shows only the latest block's render", async () => {
        const first = deferred<BlockResult>();
        const second = deferred<BlockResult>();
        vi.mocked(api.renderBlock).mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
        const a = app.openExpand("lr-1");
        const b = app.openExpand("lr-2");
        second.resolve(result("lr-2", "two"));
        await b;
        first.resolve(result("lr-1", "one"));
        await a;
        expect(app.expand?.id).toBe("lr-2");
        expect(app.expanded?.id).toBe("lr-2");
    });

    it("drops a render that lands after the sheet closed, and `y` falls back to the focused block", async () => {
        const render = deferred<BlockResult>();
        vi.mocked(api.renderBlock).mockReturnValueOnce(render.promise);
        const open = app.openExpand("lr-1");
        expect(app.commandBlock).toBeNull();
        app.closeExpand();
        render.resolve(result("lr-1", "closed"));
        await open;
        expect(app.expanded).toBeNull();
        expect(app.commandBlock).toBeNull();
    });

    it("drops a failure that lands after the sheet closed", async () => {
        const render = deferred<BlockResult>();
        vi.mocked(api.renderBlock).mockReturnValueOnce(render.promise.then(() => Promise.reject(new Error("boom"))));
        const open = app.openExpand("lr-1");
        app.closeExpand();
        render.resolve(result("lr-1", "x"));
        await open;
        expect(app.expandError).toBeNull();
    });
});

describe("requests waiting for a report", () => {
    it("opens the editor only for the report created", async () => {
        const edit = vi.fn();
        app.editHook = edit;
        vi.mocked(api.fetchReport).mockImplementation(async (path) => detail(path));
        app.editAfterLoad = "new.md";
        await app.select("other.md");
        expect(edit).not.toHaveBeenCalled();
        await app.select("new.md");
        expect(edit).toHaveBeenCalledWith("lr-1");
        expect(app.editAfterLoad).toBeNull();
    });

    type Posts = {mock: {calls: unknown[][]}};

    function framed(): {frame: HTMLIFrameElement; post: Posts} {
        const frame = document.createElement("iframe");
        document.body.append(frame);
        app.attachFrame(frame);
        return {frame, post: vi.spyOn(frame.contentWindow as Window, "postMessage")};
    }

    const fromFrame = (frame: HTMLIFrameElement, data: object): MessageEvent =>
        new MessageEvent("message", {data: {lr: 1, ...data}, origin: window.location.origin, source: frame.contentWindow});
    const settled = (frame: HTMLIFrameElement): MessageEvent => fromFrame(frame, {type: "settled", errors: 0});
    const focusPosts = (post: Posts): unknown[] => post.mock.calls.filter((call) => (call[0] as {type: string}).type === "focus-block");

    it("focuses the block when the same report settles", () => {
        const {frame, post} = framed();
        app.focusAfterReload("lr-1");
        app.onFrameMessage(settled(frame), () => {});
        expect(focusPosts(post)).toHaveLength(1);
    });

    it("leaves the focus in a dialog opened before the report reloaded", () => {
        const {frame, post} = framed();
        const dialog = document.createElement("div");
        dialog.setAttribute("aria-modal", "true");
        document.body.append(dialog);
        app.focusAfterReload("lr-1");
        app.onFrameMessage(settled(frame), () => {});
        dialog.remove();
        app.onFrameMessage(settled(frame), () => {});
        expect(focusPosts(post)).toEqual([]);
        expect(app.focusedBlock).toBe("lr-1");
    });

    it("gives a dialog the focus back when a block took it just after the dialog opened", () => {
        const {frame} = framed();
        const dialog = document.createElement("div");
        dialog.setAttribute("aria-modal", "true");
        dialog.innerHTML = "<button>Cancel</button>";
        document.body.append(dialog);
        app.onFrameMessage(fromFrame(frame, {type: "focus", id: "lr-1"}), () => {});
        const focused = document.activeElement;
        dialog.remove();
        expect(focused).toBe(dialog.querySelector("button"));
        expect(app.focusedBlock).toBe("lr-1");
    });

    it("drops a block focus when another report is shown", async () => {
        const {frame, post} = framed();
        vi.mocked(api.fetchReport).mockImplementation(async (path) => detail(path));
        app.focusAfterReload("lr-1");
        await app.select("b.md");
        app.onFrameMessage(settled(frame), () => {});
        expect(focusPosts(post)).toEqual([]);
    });

    it("drops a block focus the frame didn't take in time", () => {
        vi.useFakeTimers();
        const {frame, post} = framed();
        app.focusAfterReload("lr-1");
        vi.advanceTimersByTime(10_001);
        app.onFrameMessage(settled(frame), () => {});
        expect(focusPosts(post)).toEqual([]);
    });
});

describe("a report that failed to reload", () => {
    it("drops the error once it loads again", async () => {
        vi.mocked(api.fetchReport).mockRejectedValueOnce(new Error("busy"));
        await app.loadDetail();
        expect(app.detailError).toBe("busy");
        vi.mocked(api.fetchReport).mockImplementation(async (path) => detail(path));
        await app.loadDetail();
        expect(app.detailError).toBeNull();
    });
});

describe("a view change", () => {
    it("lands only on the report it was for", async () => {
        const change = deferred<void>();
        vi.mocked(api.setView).mockReturnValueOnce(change.promise);
        vi.mocked(api.fetchReport).mockImplementation(async (path) => detail(path));
        await app.loadDetail();
        const shown = app.showView("slides");
        await app.select("b.md");
        change.resolve();
        await shown;
        expect(app.detail).toMatchObject({path: "b.md", view: "document"});
    });

    it("shows the view chosen last when the answers cross", async () => {
        const first = deferred<void>();
        const second = deferred<void>();
        vi.mocked(api.setView).mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
        vi.mocked(api.fetchReport).mockImplementation(async (path) => detail(path));
        await app.loadDetail();
        const slides = app.showView("slides");
        const dashboard = app.showView("dashboard");
        second.resolve();
        await dashboard;
        first.resolve();
        await slides;
        expect(app.view).toBe("dashboard");
    });
});

describe("exports", () => {
    it("start once for a double click", async () => {
        const pdf = deferred<api.ExportOutcome>();
        vi.mocked(api.exportPdf).mockReset().mockReturnValue(pdf.promise);
        vi.mocked(api.exportWorkbook)
            .mockReset()
            .mockReturnValue(new Promise(() => {}));
        const first = app.exportPdf();
        void app.exportPdf();
        pdf.resolve({cancelled: true});
        await first;
        expect(api.exportPdf).toHaveBeenCalledTimes(1);
        void app.exportXlsx();
        void app.exportXlsx();
        expect(api.exportWorkbook).toHaveBeenCalledTimes(1);
    });
});
