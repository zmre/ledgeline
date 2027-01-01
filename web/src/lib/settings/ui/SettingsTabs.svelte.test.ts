// The Settings tab strip's digits: Projections joined LAST, so
// keys 1–4 keep the tabs they always had, and 5 is the new one.

import {render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {keymap} from "#ui/keys/keymap.svelte.js";
import SettingsTabs from "./SettingsTabs.svelte";

// The accrual gate, settable per test (read once at render: Books shows or not).
const gate = vi.hoisted(() => ({enabled: false}));
vi.mock("#lib/accrual/store.svelte.js", () => ({accrual: gate}));
// Whether protected books are open: Books shows for that too.
const lockedBooks = vi.hoisted(() => ({canLock: false}));
vi.mock("#lib/lockedBooks.js", () => ({lockedBooks}));
// Whether the engine can check for updates: General shows or not.
const updates = vi.hoisted(() => ({available: false}));
vi.mock("#lib/update/store.svelte.js", () => ({updates}));
// Whether the engine can launch an editor: General shows for that too.
const editor = vi.hoisted(() => ({supported: false}));
vi.mock("#lib/externalEditor/store.svelte.js", () => ({editor}));

async function press(key: string): Promise<void> {
    keymap.handle(new KeyboardEvent("keydown", {key, cancelable: true}));
    await tick();
}

const selected = (): string | null => screen.getByRole("tablist").querySelector('[aria-selected="true"]')?.textContent?.trim() ?? null;

const visible = (): (string | undefined)[] => [...screen.getByRole("tablist").querySelectorAll('[role="tab"]')].map((t) => t.textContent?.trim());

afterEach(() => {
    gate.enabled = false;
    lockedBooks.canLock = false;
    updates.available = false;
    editor.supported = false;
    keymap.reset();
});

describe("COMPONENT SettingsTabs", () => {
    it("5 selects Projections, and 1–4 keep their tabs", async () => {
        render(SettingsTabs, {tab: "accounts"});
        await press("5");
        expect(selected()).toBe("Projections");
        for (const [key, label] of [
            ["1", "Accounts"],
            ["2", "Account Aliases"],
            ["3", "hledger config"],
            ["4", "Automatic postings"],
        ]) {
            await press(key);
            expect(selected()).toBe(label);
        }
    });

    it("8 selects Sync, the last tab", async () => {
        render(SettingsTabs, {tab: "accounts"});
        await press("8");
        expect(selected()).toBe("Sync");
    });

    it("always shows Assistant, then Journal last", () => {
        render(SettingsTabs, {tab: "accounts"});
        expect(visible().slice(-2)).toEqual(["Assistant", "Journal"]);
    });

    it("numbers the visible tabs: with Books hidden, 9 is Assistant", async () => {
        render(SettingsTabs, {tab: "accounts"});
        expect(visible()).not.toContain("Books");
        await press("9");
        expect(selected()).toBe("Assistant");
        await press("0");
        expect(selected()).toBe("Assistant");
    });

    it("with Books shown (accrual helpers on), 9 is Books and Assistant has no digit", async () => {
        gate.enabled = true;
        render(SettingsTabs, {tab: "accounts"});
        expect(visible().slice(-3)).toEqual(["Books", "Assistant", "Journal"]);
        await press("9");
        expect(selected()).toBe("Books");
    });

    it("shows Books while protected books are open, with the accrual helpers off", () => {
        lockedBooks.canLock = true;
        render(SettingsTabs, {tab: "accounts"});
        expect(visible().slice(-3)).toEqual(["Books", "Assistant", "Journal"]);
    });

    it("shows General for the external editor alone (a nix install), with the digits unchanged", async () => {
        editor.supported = true;
        render(SettingsTabs, {tab: "accounts"});
        expect(visible().slice(-2)).toEqual(["Journal", "General"]);
        await press("8");
        expect(selected()).toBe("Sync");
        await press("9");
        expect(selected()).toBe("Assistant");
    });

    it("hides General when the engine can neither check for updates nor launch an editor", () => {
        render(SettingsTabs, {tab: "accounts"});
        expect(visible()).not.toContain("General");
    });

    it("with update checks available, General comes after Journal", () => {
        updates.available = true;
        render(SettingsTabs, {tab: "accounts"});
        expect(visible().slice(-2)).toEqual(["Journal", "General"]);
    });

    it("lists each digit under its visible tab's name on the help sheet", () => {
        render(SettingsTabs, {tab: "accounts"});
        const rows = keymap.help.flatMap((section) => section.rows);
        expect(rows.find((r) => r.keys === "9")?.label).toBe("Assistant");
    });
});
