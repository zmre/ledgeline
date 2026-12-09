// PDF export (plan 57 §4.2). MBR's export webview sets `window.__MBR_EXPORT__`
// before any page script, and its deferred `mbr-export-ready` script prints
// once the DOM is ready and mermaid, math and images have settled. MBR 0.9.0
// has no hook for a host to add its own wait, and wry's `window.ipc` is
// frozen, so its ready message can't be held back either.
//
// Decision: in export mode the widget renders every block SYNCHRONOUSLY, in
// its own deferred script (which runs before DOMContentLoaded, so before MBR's
// export script goes on): one synchronous XHR to `render-all`, carried by the
// session cookie the export link set. A synchronous request is deprecated on
// the main thread but works in WebKit, WebView2 and WebKitGTK; it only ever
// runs in the hidden export view. The charts are then in the page before MBR
// looks, and `settled` is already resolved.
import {isRenderAll, type RenderAll} from "../src/lib/types";

export function isExporting(win: Window): boolean {
    return (win as unknown as {__MBR_EXPORT__?: unknown}).__MBR_EXPORT__ != null;
}

/** The minimal synchronous request the export path needs (injectable for tests). */
export interface SyncRequest {
    open(method: string, url: string, async: boolean): void;
    setRequestHeader(name: string, value: string): void;
    send(body: string): void;
    readonly status: number;
    readonly responseText: string;
}

/** `render-all` for `path`, synchronously. Throws with a message on failure. */
export function renderAllSync(request: SyncRequest, path: string, width: number, widths: readonly number[] = []): RenderAll {
    request.open("POST", "/api/blocks/render-all", false);
    request.setRequestHeader("Content-Type", "application/json");
    request.send(JSON.stringify({path, width, widths}));
    if (request.status !== 200) throw new Error(`the report's blocks didn't render (HTTP ${request.status})`);
    const body: unknown = JSON.parse(request.responseText);
    if (!isRenderAll(body)) throw new Error("the report's blocks came back in an unexpected shape");
    return body;
}
