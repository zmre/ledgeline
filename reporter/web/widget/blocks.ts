// The widget's block containers: one per fence, swapped in place, updated
// only when a result's `generation` changes (flicker-free live updates).
import type {BlockResult} from "../src/lib/types";
import type {FenceSlot} from "./page";

export interface BlockView {
    ordinal: number;
    id: string | null;
    root: HTMLElement;
    body: HTMLElement;
    generation: string | null;
}

/** Replace each fence with an empty block container (a busy placeholder). */
export function mountBlocks(
    doc: Document,
    fences: readonly FenceSlot[],
    onAction: (kind: "expand" | "edit" | "up" | "down", ordinal: number) => void
): BlockView[] {
    return fences.map((fence) => {
        const root = doc.createElement("div");
        root.className = "lr-block";
        root.dataset.ordinal = String(fence.ordinal);
        root.setAttribute("aria-busy", "true");
        const bar = doc.createElement("div");
        bar.className = "lr-toolbar";
        bar.append(button(doc, "Edit", "e", () => onAction("edit", fence.ordinal)));
        bar.append(button(doc, "Expand", "f", () => onAction("expand", fence.ordinal)));
        const body = doc.createElement("div");
        body.className = "lr-body";
        body.textContent = "Loading…";
        // Top left: move the block (and its section) up or down, the mouse's
        // alt+↑/↓ — and a hint that the keys exist.
        const order = doc.createElement("div");
        order.className = "lr-order";
        order.append(button(doc, "↑", "alt+↑", () => onAction("up", fence.ordinal), "Move up"));
        order.append(button(doc, "↓", "alt+↓", () => onAction("down", fence.ordinal), "Move down"));
        root.append(order, bar, body);
        fence.replace.replaceWith(root);
        return {ordinal: fence.ordinal, id: null, root, body, generation: null};
    });
}

/**
 * MBR's slides rebuild the page from a copy of its HTML, so a block can be
 * replaced by a copy after it mounted: find the copy (by ordinal), show the
 * result there, and rewire its toolbar's buttons.
 */
function reattach(doc: Document, view: BlockView): void {
    if (view.root.isConnected) return;
    const copy = doc.querySelector<HTMLElement>(`.lr-block[data-ordinal="${view.ordinal}"]`);
    const body = copy?.querySelector<HTMLElement>(":scope > .lr-body");
    if (copy == null || body == null) return;
    const old = view.root.querySelectorAll<HTMLButtonElement>(":scope > .lr-toolbar > .lr-tool");
    copy.querySelectorAll<HTMLButtonElement>(":scope > .lr-toolbar > .lr-tool").forEach((b, i) => {
        const original = old[i];
        if (original !== undefined) b.addEventListener("click", () => original.click());
    });
    view.root = copy;
    view.body = body;
    view.generation = null;
}

function button(doc: Document, label: string, key: string, run: () => void, name = label): HTMLButtonElement {
    const b = doc.createElement("button");
    b.type = "button";
    b.className = "lr-tool";
    b.textContent = label;
    b.title = `${name} (${key})`;
    if (name !== label) b.setAttribute("aria-label", name);
    b.addEventListener("click", run);
    return b;
}

/**
 * Show `result` in `view`. Returns false when nothing changed (same
 * generation), so a live update that changed nothing touches no DOM.
 */
export function applyResult(doc: Document, view: BlockView, result: BlockResult): boolean {
    reattach(doc, view);
    if (view.generation === result.generation && view.id === result.id) return false;
    view.id = result.id;
    view.generation = result.generation;
    view.root.dataset.block = result.id;
    view.root.setAttribute("aria-busy", "false");
    const body = doc.createElement("div");
    body.className = "lr-body";
    if (result.needs === "journal") {
        // Plan 58 D8: the report has no journal yet; the SPA offers a chooser.
        const quiet = doc.createElement("div");
        quiet.className = "lr-needs";
        quiet.textContent = "Needs a journal";
        quiet.title = result.error ?? "";
        body.append(quiet);
    } else if (result.error !== null) {
        const alert = doc.createElement("div");
        alert.className = "lr-error";
        alert.setAttribute("role", "alert");
        alert.textContent = result.error;
        body.append(alert);
    } else {
        const content = doc.createElement("div");
        content.className = "lr-content";
        // The server's output: its SVG has no script, handler or url() and
        // escapes all journal text (reporter-core's renderer, proptested);
        // its HTML is sanitised. The page's CSP forbids inline script anyway.
        // A block with charts and a table shows both, in the order written.
        const parts = [result.svg, result.html];
        if (result.htmlFirst === true) parts.reverse();
        content.innerHTML = parts.filter((p) => p !== null).join("");
        body.append(content);
    }
    if (result.warnings.length > 0) {
        const list = doc.createElement("ul");
        list.className = "lr-warnings";
        for (const warning of result.warnings) {
            const item = doc.createElement("li");
            item.textContent = warning;
            list.append(item);
        }
        body.append(list);
    }
    view.body.replaceWith(body);
    view.body = body;
    return true;
}

/** A failure for every block (the request itself failed). */
export function showFailure(doc: Document, views: readonly BlockView[], message: string): void {
    for (const view of views) {
        applyResult(doc, view, {
            id: view.id ?? `#${view.ordinal}`,
            ordinal: view.ordinal,
            generation: `error:${message}`,
            svg: null,
            html: null,
            alt: "",
            table: null,
            grid: null,
            warnings: [],
            command: null,
            native: false,
            error: message,
        });
    }
}
