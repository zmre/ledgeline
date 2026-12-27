import {flushSync} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {useAppearance} from "#ui/theme/appearance.svelte.js";
import {ReporterApp} from "./app.svelte.js";
import {followTheme} from "./frameTheme.svelte.js";

let scheme: {matches: boolean; listeners: Set<(event: MediaQueryListEvent) => void>};
let stop: () => void = () => {};
beforeEach(() => {
    scheme = {matches: false, listeners: new Set()};
    vi.stubGlobal("matchMedia", (query: string) => ({
        get matches() {
            return scheme.matches;
        },
        media: query,
        addEventListener: (_: string, listener: (event: MediaQueryListEvent) => void) => scheme.listeners.add(listener),
        removeEventListener: (_: string, listener: (event: MediaQueryListEvent) => void) => scheme.listeners.delete(listener),
    }));
});
afterEach(() => {
    stop();
    vi.unstubAllGlobals();
});

describe("the report's theme", () => {
    it("is sent again when the system switches between light and dark", () => {
        const app = new ReporterApp();
        const frame = document.createElement("iframe");
        document.body.append(frame);
        app.attachFrame(frame);
        const post = vi.spyOn(frame.contentWindow as Window, "postMessage");
        const prefs = {theme: "default", uiScale: 100, uiPrefsReady: false};
        stop = $effect.root(() => {
            useAppearance(prefs);
            followTheme(app, prefs);
        });
        flushSync();
        post.mockClear();
        scheme.matches = true;
        for (const listener of scheme.listeners) listener({matches: true} as MediaQueryListEvent);
        flushSync();
        expect(post).toHaveBeenCalledExactlyOnceWith({lr: 1, type: "theme", theme: "default"}, window.location.origin);
        frame.remove();
    });
});
