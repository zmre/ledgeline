// The widget on a stand-in MBR page (jsdom).
import {afterEach, describe, expect, it, vi} from "vitest";
import type {BlockResult, RenderAll} from "../src/lib/types";
import {applyResult, mountBlocks} from "./blocks";
import {renderAllSync, type SyncRequest} from "./exportMode";
import {forwards} from "./keys";
import {focusMark, marksOf, nextMarkIndex, tooltipText} from "./marks";
import {findFences, pageInfo} from "./page";
import {start} from "./main";

const PAGE = `
<script type="application/json" data-mbr-globals>{"frontmatter": {"type": "report", "title": "Health"}, "extendedMeta": {"filePath": "reports/health.md"}}</script>
<main>
  <p>Prose</p>
  <details class="mbr-fence-collapsed"><summary>Show query</summary><pre data-mbr-claimed="ledgeline-report"><code class="language-ledgeline-report">bal fitness</code></pre></details>
  <pre><code class="language-rust">fn main() {}</code></pre>
  <pre data-mbr-claimed="ledgeline-report"><code class="language-ledgeline-report">reg habits</code></pre>
</main>`;

const result = (ordinal: number, over: Partial<BlockResult> = {}): BlockResult => ({
    id: `lr-${ordinal}`,
    ordinal,
    generation: "g1",
    svg: `<svg role="group" tabindex="0"><g class="mark" role="img" tabindex="-1" aria-label="Jan: 3" data-series="run" data-x="2026-01" data-value="3"></g><g class="mark" role="img" tabindex="-1" data-series="run" data-x="2026-02" data-value="5"></g></svg>`,
    html: null,
    alt: "",
    table: null,
    grid: null,
    warnings: [],
    command: "hledger bal fitness",
    native: false,
    error: null,
    ...over,
});

afterEach(() => {
    document.body.innerHTML = "";
    vi.restoreAllMocks();
});

describe("widget page reading", () => {
    it("finds the report's fences in document order and its path", () => {
        document.body.innerHTML = PAGE;
        expect(pageInfo(document)).toEqual({path: "reports/health.md", isReport: true});
        const fences = findFences(document);
        expect(fences.map((f) => f.ordinal)).toEqual([0, 1]);
        expect(fences[0].replace.tagName).toBe("DETAILS");
        expect(fences[1].replace.tagName).toBe("PRE");
        expect(fences[1].source).toBe("reg habits");
    });

    it("reads the note's globals after MBR's site config, as a real page orders them", () => {
        const config = `<script type="application/json" data-mbr-globals>{"__MBR_CONFIG__": {"serverMode": true}}</script>`;
        document.body.innerHTML = config + PAGE;
        expect(pageInfo(document)).toEqual({path: "reports/health.md", isReport: true});
    });

    it("ignores notes that are not reports", () => {
        document.body.innerHTML = PAGE.replace('"type": "report"', '"type": "note"');
        expect(pageInfo(document)?.isReport).toBe(false);
    });
});

describe("blocks", () => {
    it("swap only when the generation changes", () => {
        document.body.innerHTML = PAGE;
        const views = mountBlocks(document, findFences(document), () => {});
        expect(document.querySelectorAll(".lr-block").length).toBe(2);
        expect(document.querySelector("details")).toBeNull();
        expect(applyResult(document, views[0], result(0))).toBe(true);
        const body = views[0].body;
        expect(applyResult(document, views[0], result(0))).toBe(false);
        expect(views[0].body).toBe(body);
        expect(applyResult(document, views[0], result(0, {generation: "g2"}))).toBe(true);
        expect(views[0].body).not.toBe(body);
    });

    it("shows an error as an alert and warnings as a list", () => {
        document.body.innerHTML = PAGE;
        const views = mountBlocks(document, findFences(document), () => {});
        applyResult(document, views[1], result(1, {svg: null, error: "hledger failed", warnings: ["w1"]}));
        expect(views[1].root.querySelector("[role=alert]")?.textContent).toBe("hledger failed");
        expect(views[1].root.querySelector(".lr-warnings li")?.textContent).toBe("w1");
    });
});

describe("marks", () => {
    it("move with arrow keys and read their labels", () => {
        expect(nextMarkIndex(-1, "ArrowRight", 3)).toBe(0);
        expect(nextMarkIndex(2, "ArrowRight", 3)).toBe(2);
        expect(nextMarkIndex(1, "ArrowLeft", 3)).toBe(0);
        expect(nextMarkIndex(1, "End", 3)).toBe(2);
        expect(nextMarkIndex(1, "x", 3)).toBeNull();
        document.body.innerHTML = result(0).svg ?? "";
        const marks = marksOf(document.querySelector("svg")!);
        focusMark(marks, 1);
        expect(marks.map((m) => m.getAttribute("tabindex"))).toEqual(["-1", "0"]);
        expect(tooltipText(marks[0])).toBe("Jan: 3");
        expect(tooltipText(marks[1])).toBe("run · 2026-02: 5");
    });
});

describe("key forwarding", () => {
    const key = (k: string, mods: Partial<{ctrlKey: boolean; metaKey: boolean; altKey: boolean; shiftKey: boolean}> = {}) => ({
        key: k,
        ctrlKey: false,
        metaKey: false,
        altKey: false,
        shiftKey: false,
        ...mods,
    });

    it("forwards page keys but not typing, chart arrows or slide keys", () => {
        const input = document.createElement("input");
        expect(forwards(key("j"), document.body, {inChart: false, revealActive: false})).toBe(true);
        expect(forwards(key("j"), input, {inChart: false, revealActive: false})).toBe(false);
        expect(forwards(key("ArrowLeft"), document.body, {inChart: true, revealActive: false})).toBe(false);
        expect(forwards(key("f"), document.body, {inChart: true, revealActive: false})).toBe(true);
        expect(forwards(key("ArrowRight"), document.body, {inChart: false, revealActive: true})).toBe(false);
        expect(forwards(key("Escape"), document.body, {inChart: false, revealActive: true})).toBe(true);
        expect(forwards(key("Shift"), document.body, {inChart: false, revealActive: false})).toBe(false);
        expect(forwards(key("k", {metaKey: true}), document.body, {inChart: false, revealActive: true})).toBe(true);
    });
});

describe("export mode", () => {
    it("renders synchronously through the request it is given", () => {
        const body: RenderAll = {path: "reports/health.md", title: "Health", blocks: [result(0)], notice: null, problems: []};
        const calls: string[] = [];
        const request: SyncRequest = {
            open: (method, url, async) => calls.push(`${method} ${url} ${async}`),
            setRequestHeader: () => {},
            send: (b) => calls.push(b),
            status: 200,
            responseText: JSON.stringify(body),
        };
        expect(renderAllSync(request, "reports/health.md", 700).blocks).toHaveLength(1);
        expect(calls[0]).toBe("POST /api/blocks/render-all false");
        expect(JSON.parse(calls[1])).toEqual({path: "reports/health.md", width: 700});
        expect(() => renderAllSync({...request, status: 500}, "x", 1)).toThrow(/HTTP 500/);
    });

    it("fills the page before it returns, and is settled", async () => {
        document.body.innerHTML = PAGE;
        const body: RenderAll = {
            path: "reports/health.md",
            title: "Health",
            blocks: [result(0), result(1, {svg: null, html: "<table></table>"})],
            notice: null,
            problems: [],
        };
        class FakeXhr {
            status = 200;
            responseText = JSON.stringify(body);
            open(): void {}
            setRequestHeader(): void {}
            send(): void {}
        }
        vi.stubGlobal("XMLHttpRequest", FakeXhr);
        (window as unknown as {__MBR_EXPORT__?: unknown}).__MBR_EXPORT__ = {ready: "page"};
        try {
            const global = start(window);
            expect(document.querySelectorAll(".lr-block svg").length).toBe(1);
            expect(document.querySelectorAll(".lr-block table").length).toBe(1);
            await expect(global.settled).resolves.toBeUndefined();
        } finally {
            delete (window as unknown as {__MBR_EXPORT__?: unknown}).__MBR_EXPORT__;
            vi.unstubAllGlobals();
        }
    });
});
