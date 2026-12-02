// Settings → Journal: the row layout and amounts choices (plan 52) and the
// `autoSortJournal` toggle read and write the settings store.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {afterEach, describe, expect, it} from "vitest";
import {settings} from "#lib/stores/settings.svelte.js";
import JournalSettingsPanel from "./JournalSettingsPanel.svelte";

afterEach(() => {
    settings.autoSortJournal = false;
    settings.journalRows = "auto";
    settings.journalAmounts = "signed";
    settings.journalDetail = false;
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

    it("defaults to auto rows and signed amounts, and saves a choice", async () => {
        render(JournalSettingsPanel);
        expect((screen.getByTestId("journal-rows-auto") as HTMLInputElement).checked).toBe(true);
        expect((screen.getByTestId("journal-amounts-signed") as HTMLInputElement).checked).toBe(true);
        await fireEvent.click(screen.getByTestId("journal-rows-compact"));
        expect(settings.journalRows).toBe("compact");
        await fireEvent.click(screen.getByTestId("journal-amounts-debitCredit"));
        expect(settings.journalAmounts).toBe("debitCredit");
    });

    it("shows the saved row and amounts choices", () => {
        settings.journalRows = "compact";
        settings.journalAmounts = "debitCredit";
        render(JournalSettingsPanel);
        expect((screen.getByTestId("journal-rows-compact") as HTMLInputElement).checked).toBe(true);
        expect((screen.getByTestId("journal-amounts-debitCredit") as HTMLInputElement).checked).toBe(true);
    });

    it("explains the d key and has no control for detail itself", () => {
        render(JournalSettingsPanel);
        const panel = screen.getByTestId("settings-journal");
        expect(panel.textContent).toContain("to show every posting of every transaction");
        expect(panel.textContent).toContain("Debit and credit expands every transaction");
        expect(panel.querySelector("[data-testid^='journal-detail']")).toBeNull();
    });
});
