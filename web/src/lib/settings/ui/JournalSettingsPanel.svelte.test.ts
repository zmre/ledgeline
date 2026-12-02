// Settings → Journal: the `autoSortJournal` toggle reads and writes the
// settings store.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {afterEach, describe, expect, it} from "vitest";
import {settings} from "#lib/stores/settings.svelte.js";
import JournalSettingsPanel from "./JournalSettingsPanel.svelte";

afterEach(() => {
    settings.autoSortJournal = false;
});

describe("COMPONENT JournalSettingsPanel", () => {
    it("is off by default and turns automatic date order on", async () => {
        render(JournalSettingsPanel);
        const toggle = screen.getByTestId("journal-auto-sort") as HTMLInputElement;
        expect(toggle.checked).toBe(false);
        await fireEvent.click(toggle);
        expect(settings.autoSortJournal).toBe(true);
    });

    it("shows the setting as saved", () => {
        settings.autoSortJournal = true;
        render(JournalSettingsPanel);
        expect((screen.getByTestId("journal-auto-sort") as HTMLInputElement).checked).toBe(true);
    });
});
