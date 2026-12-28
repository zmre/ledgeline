// The options bar's Blocks and Export menus from the keyboard.
import {cleanup, fireEvent, render, screen} from "@testing-library/svelte";
import {flushSync, tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {app} from "#lib/app.svelte.js";
import {provideActions, resetActions} from "#lib/keys/registry.svelte.js";
import ReportsBar from "./ReportsBar.svelte";

const pdf = vi.fn();
const xlsx = vi.fn();
let stop: () => void;
beforeEach(() => {
    pdf.mockClear();
    xlsx.mockClear();
    app.path = "money.md";
    app.capabilities = {...app.capabilities, pdf: true};
    stop = $effect.root(() =>
        provideActions({
            "blocks-menu": {run: () => (app.blocksMenuOpen = !app.blocksMenuOpen)},
            "export-menu": {run: () => (app.exportMenuOpen = !app.exportMenuOpen)},
            "export-pdf": {run: pdf},
            "export-xlsx": {run: xlsx},
            "new-block": {run: vi.fn()},
            "edit-source": {run: vi.fn()},
        })
    );
    flushSync();
});
afterEach(() => {
    cleanup();
    stop();
    resetActions();
    keymap.reset();
    app.path = null;
    app.exportMenuOpen = false;
    app.blocksMenuOpen = false;
});

const text = (): string => (document.activeElement instanceof HTMLButtonElement ? (document.activeElement.textContent?.trim() ?? "") : "");

function press(key: string): void {
    const event = new KeyboardEvent("keydown", {key, bubbles: true, cancelable: true});
    document.activeElement?.dispatchEvent(event);
    keymap.handle(event);
    flushSync();
}

async function openExport(): Promise<HTMLElement> {
    render(ReportsBar);
    const trigger = document.querySelector<HTMLElement>("[data-action='export-menu']") as HTMLElement;
    trigger.focus();
    await fireEvent.click(trigger);
    await tick();
    return trigger;
}

describe("the options bar's menus", () => {
    it("open on their first item, and the arrows, Home and End move along them", async () => {
        await openExport();
        expect(screen.getAllByRole("menuitem").map((i) => i.textContent?.trim())).toEqual(["PDF", "Excel"]);
        expect(text()).toBe("PDF");
        press("ArrowDown");
        expect(text()).toBe("Excel");
        press("ArrowDown");
        expect(text()).toBe("PDF");
        press("End");
        expect(text()).toBe("Excel");
        press("Home");
        expect(text()).toBe("PDF");
        press("ArrowUp");
        expect(text()).toBe("Excel");
        press("Enter");
        expect(xlsx).toHaveBeenCalledOnce();
        expect(app.exportMenuOpen).toBe(false);
    });

    it("close on Escape and give the focus back", async () => {
        const trigger = await openExport();
        press("Escape");
        expect(app.exportMenuOpen).toBe(false);
        expect(document.activeElement).toBe(trigger);
    });

    it("close on an Escape typed in the report, which only the keymap hears", async () => {
        await openExport();
        keymap.handle(new KeyboardEvent("keydown", {key: "Escape", cancelable: true}));
        flushSync();
        expect(app.exportMenuOpen).toBe(false);
    });

    it("reach the Blocks menu's items too", async () => {
        render(ReportsBar);
        app.blocksMenuOpen = true;
        await tick();
        await tick();
        expect(text()).toContain("Add block");
        // Layout has no handler here, so it is skipped.
        press("ArrowDown");
        expect(text()).toContain("Edit markdown");
    });
});
