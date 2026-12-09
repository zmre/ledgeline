// The widget on a stand-in MBR page (jsdom).
import {afterEach, describe, expect, it, vi} from "vitest";
import type {BlockResult, RenderAll} from "../src/lib/types";
import {applyResult, mountBlocks} from "./blocks";
import {renderAllSync, type SyncRequest} from "./exportMode";
import {forwards} from "./keys";
import {focusMark, marksOf, nextMarkIndex, tooltipText} from "./marks";
import {findFences, pageInfo} from "./page";
import {start} from "./main";
import {setNavigation, trackNavigation} from "./navigation";
import {readFileSync} from "node:fs";
import {dirname, join} from "node:path";
import {fileURLToPath} from "node:url";

const widgetCss = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "widget.css"), "utf8");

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
        expect(pageInfo(document)).toEqual({path: "reports/health.md", isReport: true, slideAdvance: null});
        const fences = findFences(document);
        expect(fences.map((f) => f.ordinal)).toEqual([0, 1]);
        expect(fences[0].replace.tagName).toBe("DETAILS");
        expect(fences[1].replace.tagName).toBe("PRE");
        expect(fences[1].source).toBe("reg habits");
    });

    it("reads the note's globals after MBR's site config, as a real page orders them", () => {
        const config = `<script type="application/json" data-mbr-globals>{"__MBR_CONFIG__": {"serverMode": true}}</script>`;
        document.body.innerHTML = config + PAGE;
        expect(pageInfo(document)).toEqual({path: "reports/health.md", isReport: true, slideAdvance: null});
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

    it("shows charts and a table together, in the order the block lists them", () => {
        document.body.innerHTML = PAGE;
        const views = mountBlocks(document, findFences(document), () => {});
        const table = "<table><tr><td>1</td></tr></table>";
        applyResult(document, views[0], result(0, {html: table}));
        const content = () => [...(views[0].root.querySelector(".lr-content")?.children ?? [])].map((e) => e.tagName.toLowerCase());
        expect(content()).toEqual(["svg", "table"]);
        applyResult(document, views[0], result(0, {html: table, htmlFirst: true, generation: "g2"}));
        expect(content()).toEqual(["table", "svg"]);
    });

    it("shows an error as an alert and warnings as a list", () => {
        document.body.innerHTML = PAGE;
        const views = mountBlocks(document, findFences(document), () => {});
        applyResult(document, views[1], result(1, {svg: null, error: "hledger failed", warnings: ["w1"]}));
        expect(views[1].root.querySelector("[role=alert]")?.textContent).toBe("hledger failed");
        expect(views[1].root.querySelector(".lr-warnings li")?.textContent).toBe("w1");
    });
});

// Plan 58 D8: a report without a journal shows a quiet placeholder per
// block, not the same red error over and over.
describe("a block that needs a journal", () => {
    it("is a quiet placeholder, not an alert", () => {
        document.body.innerHTML = PAGE;
        const views = mountBlocks(document, findFences(document), () => {});
        applyResult(document, views[0], result(0, {svg: null, error: "This report has no journal yet.", needs: "journal"}));
        expect(views[0].root.querySelector("[role=alert]")).toBeNull();
        expect(views[0].root.querySelector(".lr-needs")?.textContent).toBe("Needs a journal");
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
        expect(JSON.parse(calls[1])).toEqual({path: "reports/health.md", width: 700, widths: []});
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

// Plan 58 D1: a block added (or a source edit) while the page was open. The
// server renders the report on disk; when its blocks no longer match the
// page's fences the page is out of date and reloads, once per text.
describe("an out-of-date page", () => {
    const renderAll = (blocks: BlockResult[]): RenderAll => ({path: "reports/health.md", title: "Health", blocks, notice: null, problems: []});

    async function startWith(body: RenderAll, reload: () => void): Promise<void> {
        document.body.innerHTML = PAGE;
        vi.stubGlobal(
            "fetch",
            vi.fn(async () => new Response(JSON.stringify(body), {status: 200, headers: {"Content-Type": "application/json"}}))
        );
        const global = start(window, {reload, storage: window.sessionStorage});
        await global.settled;
    }

    afterEach(() => {
        vi.unstubAllGlobals();
        window.sessionStorage.clear();
    });

    it("reloads when the report has a block the page doesn't", async () => {
        const reload = vi.fn();
        await startWith(renderAll([result(0), result(1), result(2)]), reload);
        expect(reload).toHaveBeenCalledTimes(1);
    });

    it("doesn't reload twice for the same text (MBR not caught up yet)", async () => {
        const reload = vi.fn();
        const body = renderAll([result(0), result(1), result(2)]);
        await startWith(body, reload);
        await startWith(body, reload);
        expect(reload).toHaveBeenCalledTimes(1);
    });

    it("leaves a page that matches alone", async () => {
        const reload = vi.fn();
        await startWith(renderAll([result(0), result(1)]), reload);
        expect(reload).not.toHaveBeenCalled();
        expect(document.querySelectorAll(".lr-block svg").length).toBe(2);
    });
});

// Plan 58 D2: the focus ring is for keyboard navigation only, the same for
// every block: a block focused after a mouse-driven save shows none.
describe("the focus ring", () => {
    afterEach(() => {
        delete document.documentElement.dataset.lrNav;
    });

    it("is drawn for the selected block, else only while navigating by keyboard", () => {
        // The selected block (`.lr-focused`: j/k or a click) has the ring;
        // every other ring (focus-visible) is scoped to keyboard navigation.
        const rules = widgetCss
            .replace(/\/\*[\s\S]*?\*\//g, "")
            .split("}")
            .map((r) => r.trim())
            .filter((r) => /lr-focused|focus-visible/.test(r.split("{")[0] ?? ""));
        expect(rules.length).toBeGreaterThan(0);
        for (const rule of rules) {
            const selectors = (rule.split("{")[0] ?? "").split(",").map((s) => s.trim());
            const draws = /box-shadow:(?!\s*none)|outline:\s*2px/.test(rule.split("{")[1] ?? "");
            if (!draws) continue;
            for (const selector of selectors) {
                if (selector === ".lr-block.lr-focused") continue;
                expect(selector, rule).toMatch(/^html\[data-lr-nav="keys"\]/);
            }
        }
    });

    it("follows the last input: keys turn it on, the pointer turns it off", () => {
        document.body.innerHTML = PAGE;
        trackNavigation(window);
        window.dispatchEvent(new KeyboardEvent("keydown", {key: "j"}));
        expect(document.documentElement.dataset.lrNav).toBe("keys");
        window.dispatchEvent(new Event("pointerdown"));
        expect(document.documentElement.dataset.lrNav).toBe("pointer");
    });

    it("a block focused for a write made with the mouse shows no ring", () => {
        document.documentElement.dataset.lrNav = "pointer";
        setNavigation(document, false);
        expect(document.documentElement.dataset.lrNav).toBe("pointer");
        setNavigation(document, true);
        expect(document.documentElement.dataset.lrNav).toBe("keys");
    });
});
