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
