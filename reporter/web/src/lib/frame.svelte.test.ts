// The SPA's side of the frame protocol: forwarded keys reach the keymap,
// and only from the report frame.
import {describe, expect, it, vi} from "vitest";
import {ReporterApp} from "./app.svelte";
import {claimedKeys, keyEventFrom} from "./frame";

function framed(): {app: ReporterApp; frame: HTMLIFrameElement} {
    const app = new ReporterApp();
    const frame = document.createElement("iframe");
    document.body.append(frame);
    app.attachFrame(frame);
    return {app, frame};
}

const keyData = {lr: 1, type: "key", key: "j", code: "KeyJ", ctrl: false, meta: false, alt: false, shift: false};

describe("frame messages", () => {
    it("replay a forwarded key into the keymap", () => {
        const {app, frame} = framed();
        const handle = vi.fn();
        app.onFrameMessage(new MessageEvent("message", {data: keyData, origin: window.location.origin, source: frame.contentWindow}), handle);
        expect(handle).toHaveBeenCalledOnce();
        expect((handle.mock.calls[0][0] as KeyboardEvent).key).toBe("j");
    });

    it("ignore other windows, other origins and malformed messages", () => {
        const {app, frame} = framed();
        const handle = vi.fn();
        app.onFrameMessage(new MessageEvent("message", {data: keyData, origin: window.location.origin, source: window}), handle);
        app.onFrameMessage(new MessageEvent("message", {data: keyData, origin: "http://evil.test", source: frame.contentWindow}), handle);
        app.onFrameMessage(new MessageEvent("message", {data: {...keyData, lr: 2}, origin: window.location.origin, source: frame.contentWindow}), handle);
        expect(handle).not.toHaveBeenCalled();
    });

    it("track the focused block", () => {
        const {app, frame} = framed();
        app.onFrameMessage(
            new MessageEvent("message", {data: {lr: 1, type: "focus", id: "lr-1"}, origin: window.location.origin, source: frame.contentWindow}),
            () => {}
        );
        expect(app.focusedBlock).toBe("lr-1");
    });

    it("claim the registry's keys", () => {
        expect(claimedKeys(undefined, true)).toEqual(expect.arrayContaining(["j", "g", "meta+e", "ctrl+d", "?", "/"]));
        expect(claimedKeys(undefined, false)).toEqual(expect.arrayContaining(["ctrl+e", "ctrl+k"]));
        expect(keyEventFrom({lr: 1, type: "key", key: "e", code: "KeyE", ctrl: false, meta: true, alt: false, shift: false}).metaKey).toBe(true);
    });
});

// The block a write refocuses shows its ring only when the
// write came from the keyboard.
describe("refocusing after a write", () => {
    it("tells the frame whether the reader is on the keyboard", () => {
        const {app, frame} = framed();
        const post = vi.spyOn(frame.contentWindow as Window, "postMessage");
        const ready = {lr: 1, type: "ready", path: "r.md", blocks: [{id: "lr-1", ordinal: 0}]};
        app.navigatingByKeys = false;
        app.focusAfterReload("lr-1");
        app.onFrameMessage(new MessageEvent("message", {data: ready, origin: window.location.origin, source: frame.contentWindow}), () => {});
        expect(post).toHaveBeenCalledWith({lr: 1, type: "focus-block", id: "lr-1", keys: false}, window.location.origin);
        app.navigatingByKeys = true;
        app.focusAfterReload("lr-1");
        app.onFrameMessage(new MessageEvent("message", {data: ready, origin: window.location.origin, source: frame.contentWindow}), () => {});
        expect(post).toHaveBeenCalledWith({lr: 1, type: "focus-block", id: "lr-1", keys: true}, window.location.origin);
    });
});

// On the desktop, Excel goes through the save dialog PDF uses
// (it starts in the last export folder, else the books folder), not Downloads.
describe("Excel export", () => {
    it("hands the workbook to the desktop's save dialog", async () => {
        const app = new ReporterApp();
        app.capabilities = {pdf: true, dialogs: true, share: false, openLedgeline: false};
        app.path = "reports/health.md";
        const calls: {url: string; body: unknown}[] = [];
        vi.stubGlobal(
            "fetch",
            vi.fn(async (url: string, init?: RequestInit) => {
                calls.push({url, body: JSON.parse(String(init?.body))});
                return Response.json({saved: "/books/health.xlsx"});
            })
        );
        const click = vi.spyOn(HTMLAnchorElement.prototype, "click");
        try {
            await app.exportXlsx();
            expect(calls).toEqual([{url: "/api/export/xlsx", body: {path: "reports/health.md"}}]);
            expect(click).not.toHaveBeenCalled();
            expect(app.notice?.text).toBe("Saved /books/health.xlsx");
        } finally {
            vi.unstubAllGlobals();
            click.mockRestore();
        }
    });

    it("downloads it under the server's name where there is no desktop", async () => {
        const app = new ReporterApp();
        app.path = "reports/health.md";
        const headers = {"Content-Type": "application/x-workbook", "Content-Disposition": "attachment; filename*=UTF-8''health.xlsx"};
        vi.stubGlobal("fetch", () => Promise.resolve(new Response("PK", {headers})));
        vi.stubGlobal("URL", Object.assign(URL, {createObjectURL: () => "blob:x", revokeObjectURL: () => {}}));
        const names: string[] = [];
        const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) {
            names.push(this.download);
        });
        try {
            await app.exportXlsx();
            expect(names).toEqual(["health.xlsx"]);
            expect(app.notice).toBeNull();
        } finally {
            vi.unstubAllGlobals();
            click.mockRestore();
        }
    });
});
