// Ledgeline Reporter's widget: injected into every MBR page
// by the server (`<script defer src="/.ledgeline-reporter/widget.js">`). On a
// `type: report` page it replaces each `ledgeline-report` fence with the
// block's rendered chart or table, keeps them current, makes charts readable
// by keyboard, and hands every other key to the SPA around the frame.
import {hostMessage, keyMessage, type FrameMessage, type ScrollAction} from "../src/lib/protocol";
import {isRenderAll, type BlockResult, type RenderAll} from "../src/lib/types";
import {applyResult, mountBlocks, showFailure, type BlockView} from "./blocks";
import {isExporting, renderAllSync} from "./exportMode";
import {slideHeights, watchSlides} from "./slides";
import {watchSlideshow, type Slideshow} from "./slideshow";
import {claimToken, forwards, isEditable} from "./keys";
import {focusMark, markRef, marksOf, nextMarkIndex, tooltipText} from "./marks";
import {setNavigation, trackNavigation} from "./navigation";
import {findFences, pageInfo} from "./page";
import {shouldReload, windowNameMemory, type ReloadMemory} from "./stale";
import {watchTaps} from "./taps";
import {applyTheme, themePref} from "./theme";

export const VERSION = "1";

interface ReporterGlobal {
    version: string;
    settled: Promise<void>;
}

declare global {
    interface Window {
        ledgelineReporter?: ReporterGlobal;
    }
}

const RESIZE_DEBOUNCE_MS = 200;

/** What tests replace: how the page reloads, and where that is remembered. */
export interface StartOptions {
    reload?: () => void;
    storage?: ReloadMemory | null;
}

/** sessionStorage when it works (it can exist and still throw on use), else `window.name`. */
function sessionMemory(win: Window): ReloadMemory | null {
    try {
        const storage = win.sessionStorage;
        storage.setItem("lr-probe", "1");
        storage.removeItem("lr-probe");
        return storage;
    } catch {
        try {
            return windowNameMemory(win);
        } catch {
            return null;
        }
    }
}

/** Start the widget on `win`'s document. Returns the global it published. */
export function start(win: Window, options: StartOptions = {}): ReporterGlobal {
    const doc = win.document;
    const exporting = isExporting(win);
    const dark = win.matchMedia?.("(prefers-color-scheme: dark)").matches ?? false;
    applyTheme(doc, themePref(doc), dark, exporting);

    let settle: () => void = () => {};
    const settled = new Promise<void>((resolve) => (settle = resolve));
    const global: ReporterGlobal = {version: VERSION, settled};
    win.ledgelineReporter = global;

    const info = pageInfo(doc);
    if (info === null || !info.isReport || info.path === "") {
        settle();
        return global;
    }
    const embedded = win.parent !== win;
    const post = (message: FrameMessage): void => {
        if (embedded) win.parent.postMessage(message, win.location.origin);
    };

    const views: BlockView[] = mountBlocks(doc, findFences(doc), (kind, ordinal) => {
        const id = views[ordinal]?.id;
        if (id === null || id === undefined) return;
        if (kind === "up" || kind === "down") post({lr: 1, type: "move", id, direction: kind});
        else post(kind === "expand" ? {lr: 1, type: "expand", id} : {lr: 1, type: "edit", id});
    });
    const width = (): number => Math.round(views[0]?.root.clientWidth || doc.documentElement.clientWidth || 640);
    // Each block is drawn at its own width (a dashboard's differ): drawn at
    // another's and scaled to fit, its text and height would grow or shrink.
    // 0: not laid out (a hidden slide); the server uses `width` then.
    const widths = (): number[] => views.map((v) => Math.round(v.root.clientWidth));

    const show = (body: RenderAll): number => {
        let errors = 0;
        for (const result of body.blocks) {
            const view = views[result.ordinal];
            if (view === undefined) continue;
            applyResult(doc, view, result);
            if (result.error !== null) errors += 1;
        }
        wireCharts();
        return errors;
    };

    if (exporting) {
        try {
            show(renderAllSync(new XMLHttpRequest(), info.path, width(), widths()));
        } catch (error) {
            showFailure(doc, views, String(error instanceof Error ? error.message : error));
        }
        settle();
        return global;
    }

    // ---- live: render, re-render on changes and resizes ----
    const reload = options.reload ?? (() => win.location.reload());
    const memory = options.storage === undefined ? sessionMemory(win) : options.storage;
    trackNavigation(win);
    keepHeadingsOpen(doc);
    // `fill=yes` blocks: the height each asks for, by
    // ordinal, measured from the spare room in its dashboard cell. On
    // slides, the present slide's charts too (`slideHeights`).
    let fillHeights: number[] = [];
    let inflight: AbortController | null = null;
    /** Draw the present slide's charts again when they can grow into it; true when they will. */
    const growSlide = (): boolean => {
        const grown = slideHeights(doc, views, fillHeights);
        if (grown === null) return false;
        fillHeights = grown;
        queueMicrotask(() => void render());
        return true;
    };
    const fitSlides = watchSlides(win, growSlide);
    // Slides that advance on their own (`slide-advance:`, the `a` key).
    let slideshow: Slideshow | null = null;
    watchSlideshow(win, info.slideAdvance, (show) => (slideshow = show));
    const render = async (): Promise<void> => {
        inflight?.abort();
        const abort = new AbortController();
        inflight = abort;
        try {
            const response = await win.fetch("/api/blocks/render-all", {
                method: "POST",
                headers: {"Content-Type": "application/json", Accept: "application/json"},
                body: JSON.stringify({path: info.path, width: width(), widths: widths(), heights: fillHeights}),
                credentials: "same-origin",
                signal: abort.signal,
            });
            if (!response.ok) throw new Error(`the report's blocks didn't render (HTTP ${response.status})`);
            const body: unknown = await response.json();
            if (!isRenderAll(body)) throw new Error("the report's blocks came back in an unexpected shape");
            // The report gained or lost a block since this page
            // loaded; only a reload shows it (and its prose).
            if (shouldReload(memory, info.path, views.length, body)) {
                reload();
                return;
            }
            const errors = show(body);
            fitSlides();
            // A fill block with room to spare is drawn again, taller.
            const grown = fillTargets(views, body.blocks, fillHeights);
            if (grown !== null) {
                fillHeights = grown;
                queueMicrotask(() => void render());
            } else growSlide();
            post({lr: 1, type: "settled", errors});
        } catch (error) {
            if (abort.signal.aborted) return;
            showFailure(doc, views, String(error instanceof Error ? error.message : error));
            post({lr: 1, type: "settled", errors: views.length});
        } finally {
            if (inflight === abort) inflight = null;
            settle();
        }
    };

    // Any block's width changing by 8px or more draws them again.
    let resizeTimer: ReturnType<typeof setTimeout> | undefined;
    let lastWidths = widths();
    if (typeof ResizeObserver !== "undefined" && views.length > 0) {
        const observer = new ResizeObserver(() => {
            const now = widths();
            if (now.every((w, i) => Math.abs(w - (lastWidths[i] ?? 0)) < 8)) return;
            lastWidths = now;
            // New widths reflow the row: fill blocks start from their own
            // height again and grow into what the row has to spare.
            fillHeights = [];
            clearTimeout(resizeTimer);
            resizeTimer = setTimeout(() => void render(), RESIZE_DEBOUNCE_MS);
        });
        for (const view of views) observer.observe(view.root);
    }

    // ---- charts: tooltip, crosshair, roving focus ----
    const tooltip = doc.createElement("div");
    tooltip.className = "lr-tooltip";
    tooltip.setAttribute("role", "status");
    tooltip.hidden = true;
    doc.body.append(tooltip);

    function showTip(mark: Element): void {
        const box = mark.getBoundingClientRect();
        tooltip.textContent = tooltipText(mark);
        tooltip.hidden = false;
        tooltip.style.left = `${Math.round(box.left + box.width / 2 + win.scrollX)}px`;
        tooltip.style.top = `${Math.round(box.top + win.scrollY)}px`;
        mark.closest("svg")
            ?.querySelectorAll(".lr-hover")
            .forEach((m) => m.classList.remove("lr-hover"));
        mark.classList.add("lr-hover");
    }
    function hideTip(): void {
        tooltip.hidden = true;
        doc.querySelectorAll(".lr-hover").forEach((m) => m.classList.remove("lr-hover"));
    }

    function wireCharts(): void {
        for (const view of views) {
            const svg = view.body.querySelector("svg");
            if (svg === null || svg.hasAttribute("data-lr-wired")) continue;
            svg.setAttribute("data-lr-wired", "");
            const blockId = view.id ?? "";
            svg.addEventListener("pointerover", (event) => {
                const mark = (event.target as Element | null)?.closest?.("g.mark");
                if (mark) showTip(mark);
            });
            svg.addEventListener("pointerleave", hideTip);
            svg.addEventListener("focusin", (event) => {
                const mark = (event.target as Element | null)?.closest?.("g.mark");
                if (mark) showTip(mark);
                post({lr: 1, type: "focus", id: blockId});
            });
            svg.addEventListener("focusout", hideTip);
            svg.addEventListener("keydown", (event) => {
                if (event.ctrlKey || event.metaKey || event.altKey) return;
                const marks = marksOf(svg);
                const current = marks.findIndex((m) => m === doc.activeElement);
                if (event.key === "Escape") {
                    event.preventDefault();
                    event.stopPropagation();
                    (svg as unknown as HTMLElement).focus();
                    if (current < 0) (view.root as HTMLElement).focus();
                    return;
                }
                if (event.key === "Enter") {
                    event.preventDefault();
                    event.stopPropagation();
                    const mark = marks[current];
                    post({lr: 1, type: "expand", id: blockId, ...(mark === undefined ? {} : {mark: markRef(mark)})});
                    return;
                }
                const next = nextMarkIndex(current, event.key, marks.length);
                if (next === null) return;
                event.preventDefault();
                event.stopPropagation();
                focusMark(marks, next);
            });
        }
    }

    // ---- blocks: j/k from the SPA ----
    let focused = -1;
    function moveBlock(move: "next" | "prev" | "first" | "last"): void {
        if (views.length === 0) return;
        focusBlock(
            move === "first" ? 0 : move === "last" ? views.length - 1 : move === "next" ? Math.min(views.length - 1, focused + 1) : Math.max(0, focused - 1),
            {scroll: true, mark: true}
        );
    }

    /**
     * Make block `index` the one `e`/`f` act on. `mark`: show it as selected
     * (j/k, a click); a block refocused after a write made with the mouse is
     * focused for the keys but not marked.
     */
    function focusBlock(index: number, {scroll, mark}: {scroll: boolean; mark: boolean}): void {
        const view = views[index];
        if (view === undefined) return;
        focused = index;
        view.root.tabIndex = -1;
        if (scroll) view.root.scrollIntoView({block: "nearest", behavior: "smooth"});
        const svg = view.body.querySelector("svg") as unknown as HTMLElement | null;
        (svg ?? view.root).focus({preventScroll: true});
        doc.querySelectorAll(".lr-block.lr-focused").forEach((b) => b.classList.remove("lr-focused"));
        if (mark) view.root.classList.add("lr-focused");
        post({lr: 1, type: "focus", id: view.id});
    }

    // A click anywhere in a block selects it, so `e` and `f` work on it
    // (its toolbar buttons and the chart's own marks do their own thing).
    doc.addEventListener("click", (event) => {
        const target = event.target as Element | null;
        if (target === null || target.closest(".lr-tool, a, button, input, select, textarea") !== null) return;
        const root = target.closest(".lr-block");
        if (root === null) return;
        const index = views.findIndex((v) => v.root === root);
        if (index >= 0 && !(root.classList.contains("lr-focused") && focused === index)) focusBlock(index, {scroll: false, mark: true});
    });

    if (embedded) watchTaps(win, () => post({lr: 1, type: "tap"}));

    // ---- scrolling the SPA asks for (MBR's reading actions, MD9) ----
    function scroll(action: ScrollAction): void {
        const call = (name: string, n?: number): boolean => {
            const fn = (win as unknown as {mbr?: Record<string, ((n?: number) => void) | undefined>}).mbr?.[name];
            if (typeof fn !== "function") return false;
            fn(n);
            return true;
        };
        const page = win.innerHeight;
        const fallback: Record<ScrollAction, () => void> = {
            "line-down": () => win.scrollBy({top: 40}),
            "line-up": () => win.scrollBy({top: -40}),
            "half-down": () => win.scrollBy({top: page / 2}),
            "half-up": () => win.scrollBy({top: -page / 2}),
            "page-down": () => win.scrollBy({top: page * 0.9}),
            "page-up": () => win.scrollBy({top: -page * 0.9}),
            top: () => win.scrollTo({top: 0}),
            bottom: () => win.scrollTo({top: doc.body.scrollHeight}),
        };
        const done =
            action === "line-down"
                ? call("scrollLine", 1)
                : action === "line-up"
                  ? call("scrollLine", -1)
                  : action === "half-down"
                    ? call("scrollHalfPage", 1)
                    : action === "half-up"
                      ? call("scrollHalfPage", -1)
                      : action === "page-down"
                        ? call("scrollPage", 1)
                        : action === "page-up"
                          ? call("scrollPage", -1)
                          : action === "top"
                            ? call("scrollToTop")
                            : call("scrollToBottom");
        if (!done) fallback[action]();
    }

    // ---- keys: Reporter owns them in a frame ----
    let claimed = new Set<string>();
    // Moving through the deck by hand pauses a playing slideshow. Caught
    // first (capture), before Reveal's own key handling can stop the event.
    win.addEventListener(
        "keydown",
        (event) => {
            if (slideshow?.playing === true && !event.ctrlKey && !event.metaKey && !event.altKey && DECK_KEYS.has(event.key)) slideshow.pause();
        },
        true
    );
    const revealActive = (): boolean => doc.querySelector(".reveal.ready, .reveal-viewport") !== null;
    win.addEventListener(
        "keydown",
        (event) => {
            const target = event.target as Element | null;
            if (!embedded) {
                // A page opened on its own: `a` still plays the slides.
                if (event.key === "a" && !event.ctrlKey && !event.metaKey && !event.altKey && slideshow !== null && !isEditable(target)) {
                    event.preventDefault();
                    event.stopImmediatePropagation();
                    slideshow.toggle();
                }
                return;
            }
            const inChart = target?.closest?.(".lr-block svg") != null;
            if (!forwards(event, target, {inChart, revealActive: revealActive()})) return;
            const token = claimToken(event);
            if (claimed.has(token)) {
                event.preventDefault();
                event.stopImmediatePropagation();
            }
            post(keyMessage(event));
        },
        {capture: true}
    );

    win.addEventListener("message", (event: MessageEvent) => {
        if (event.origin !== win.location.origin || event.source !== win.parent) return;
        const message = hostMessage(event.data);
        if (message === null) return;
        switch (message.type) {
            case "changed":
                void render();
                break;
            case "scroll":
                scroll(message.action);
                break;
            case "block":
                setNavigation(doc, true);
                moveBlock(message.move);
                break;
            case "theme":
                applyTheme(doc, message.theme, win.matchMedia?.("(prefers-color-scheme: dark)").matches ?? false, false);
                break;
            case "claim":
                claimed = new Set(message.keys);
                break;
            case "insets":
                for (const side of ["top", "right", "bottom", "left"] as const)
                    doc.documentElement.style.setProperty(`--lr-inset-${side}`, `${message[side]}px`);
                break;
            case "slides":
                if (message.action === "toggle") slideshow?.toggle();
                else if (message.action === "play") slideshow?.play();
                else slideshow?.pause();
                break;
            case "focus-block": {
                setNavigation(doc, message.keys === true);
                const at = views.findIndex((v) => v.id === message.id);
                if (at >= 0) focusBlock(at, {scroll: true, mark: message.keys === true});
                break;
            }
        }
    });

    post({lr: 1, type: "ready", path: info.path, blocks: views.map((v) => ({id: v.id ?? "", ordinal: v.ordinal}))});
    void render().then(() => post({lr: 1, type: "ready", path: info.path, blocks: views.map((v) => ({id: v.id ?? "", ordinal: v.ordinal}))}));
    return global;
}

/**
 * MBR folds a section when its heading is clicked (or Enter/space on it).
 * In a report that only ever hides things by accident,
 * so the clicks and keys stop here, before MBR's own listener on the
 * heading sees them; a permalink inside the heading still works.
 */
/** Keys that move a Reveal deck by hand. */
const DECK_KEYS = new Set(["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", " ", "PageUp", "PageDown", "Home", "End", "n", "p", "h", "j", "k", "l"]);

export function keepHeadingsOpen(doc: Document): void {
    const heading = (event: Event): Element | null => {
        const target = event.target instanceof Element ? event.target : null;
        if (target === null || target.closest("a") !== null) return null;
        return target.closest(".mbr-collapsible");
    };
    doc.addEventListener(
        "click",
        (event) => {
            if (heading(event) !== null) event.stopPropagation();
        },
        true
    );
    doc.addEventListener(
        "keydown",
        (event) => {
            if ((event.key === "Enter" || event.key === " ") && heading(event) !== null) event.stopPropagation();
        },
        true
    );
}

/**
 * The heights `fill=yes` blocks should be drawn at, or null when none
 * changes by 8px or more. A fill block in a dashboard cell stretches to the
 * row (CSS); the room below its content is what it may grow by. Its chart
 * is drawn at its own width, so a CSS pixel is about an SVG unit; the ratio
 * corrects the rest. Never shrinks below the drawing's own height.
 */
export function fillTargets(views: readonly BlockView[], results: readonly BlockResult[], current: readonly number[]): number[] | null {
    const next = [...current];
    let changed = false;
    for (const result of results) {
        if (result.fill !== true) continue;
        const view = views[result.ordinal];
        if (view === undefined || view.root.closest(".mbr-grid") === null) continue;
        const svg = view.body.querySelector("svg");
        const drawn = Number(svg?.getAttribute("height") ?? "0");
        const shown = svg?.getBoundingClientRect().height ?? 0;
        if (svg == null || drawn <= 0 || shown <= 0) continue;
        const spare = view.root.clientHeight - view.body.offsetHeight;
        if (spare < 8) continue;
        const target = Math.round(drawn + spare * (drawn / shown));
        if (Math.abs(target - (next[result.ordinal] ?? 0)) < 8) continue;
        while (next.length < result.ordinal) next.push(0);
        next[result.ordinal] = target;
        changed = true;
    }
    return changed ? next : null;
}
