// downloadBlob: the share sheet in the app, a Blob download in a browser,
// text written as UTF-8 either way. Node project: window, document and URL
// are stubbed per test.

import {afterEach, describe, expect, it, vi} from "vitest";
import {MESSAGE_HANDLER} from "#ui/native/detect.js";
import {toBase64} from "#ui/native/share.js";
import {downloadBlob, servedFile} from "./download";

afterEach(() => {
    vi.unstubAllGlobals();
});

describe("UNIT servedFile", () => {
    it("takes the name and type the server gives", async () => {
        const headers = {"Content-Type": "application/x-test", "Content-Disposition": "attachment; filename*=UTF-8''%C3%A9t%C3%A9%201.xlsx"};
        const file = await servedFile(new Response("PK", {headers}), "report.xlsx");
        expect(file).toMatchObject({name: "été 1.xlsx", mime: "application/x-test"});
        expect(new TextDecoder().decode(file.bytes)).toBe("PK");
        expect((await servedFile(new Response("PK"), "report.xlsx")).name).toBe("report.xlsx");
    });
});

describe("UNIT downloadBlob", () => {
    it("hands the bytes to the app's share sheet in the app", () => {
        const posted: unknown[] = [];
        vi.stubGlobal("window", {
            __LEDGELINE_NATIVE__: {platform: "ios", idiom: "phone", version: 1},
            webkit: {messageHandlers: {[MESSAGE_HANDLER]: {postMessage: (message: unknown) => posted.push(message)}}},
        });
        vi.stubGlobal("document", {documentElement: {classList: {contains: () => false}}});
        downloadBlob("books.journal", "text/plain", "; café\n");
        expect(posted).toEqual([{type: "share", filename: "books.journal", mime: "text/plain", base64: toBase64(new TextEncoder().encode("; café\n"))}]);
    });

    it("downloads through an anchor in a browser", () => {
        const clicked: {href: string; download: string}[] = [];
        const anchor = {
            href: "",
            download: "",
            click() {
                clicked.push({href: this.href, download: this.download});
            },
            remove: vi.fn(),
        };
        vi.stubGlobal("window", {});
        vi.stubGlobal("document", {
            documentElement: {classList: {contains: () => false}},
            createElement: () => anchor,
            body: {appendChild: vi.fn()},
        });
        const revoke = vi.fn();
        vi.stubGlobal("URL", {createObjectURL: () => "blob:fake", revokeObjectURL: revoke});
        downloadBlob("books.journal", "text/plain", "x");
        expect(clicked).toEqual([{href: "blob:fake", download: "books.journal"}]);
        expect(anchor.remove).toHaveBeenCalled();
        expect(revoke).toHaveBeenCalledWith("blob:fake");
    });
});
