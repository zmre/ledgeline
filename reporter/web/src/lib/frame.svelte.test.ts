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

// Plan 58 D2: the block a write refocuses shows its ring only when the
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

// Plan 58 D6: on the desktop, Excel goes through the save dialog PDF uses
// (it starts in the last export folder, else the books folder), not Downloads.
describe("Excel export", () => {
    it("hands the workbook to the desktop's save dialog", async () => {
        const app = new ReporterApp();
        app.capabilities = {pdf: true, dialogs: true, openLedgeline: false};
        app.path = "reports/health.md";
        const calls: {url: string; type: string | null}[] = [];
        const rendered = {path: "reports/health.md", title: "Health", blocks: [], notice: null, problems: []};
        vi.stubGlobal(
            "fetch",
            vi.fn(async (url: string, init?: RequestInit) => {
                calls.push({url, type: new Headers(init?.headers).get("Content-Type")});
                const body = url.startsWith("/api/export/xlsx") ? {saved: "/books/health.xlsx"} : rendered;
                return new Response(JSON.stringify(body), {status: 200, headers: {"Content-Type": "application/json"}});
            })
        );
        const click = vi.spyOn(HTMLAnchorElement.prototype, "click");
        try {
            await app.exportXlsx(() => "2026-12-08 12:00");
            expect(calls.map((c) => c.url)).toEqual(["/api/blocks/render-all", "/api/export/xlsx?name=health.xlsx"]);
            expect(calls[1].type).toBe("application/octet-stream");
            expect(click).not.toHaveBeenCalled();
            expect(app.notice?.text).toBe("Saved /books/health.xlsx");
        } finally {
            vi.unstubAllGlobals();
            click.mockRestore();
        }
    });
});
