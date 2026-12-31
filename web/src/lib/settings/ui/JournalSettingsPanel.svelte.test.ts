// Settings → Journal: the row layout and amounts choices and the
// `autoSortJournal` and `importExplicitCosts` toggles read and write the
// settings store; the notice of
// files read outside the folder (issue #157) reads the journal store.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {settings} from "#lib/stores/settings.svelte.js";
import JournalSettingsPanel from "./JournalSettingsPanel.svelte";

const held = vi.hoisted(() => ({outsideFiles: [] as string[]}));
vi.mock("#lib/stores/journal.svelte.js", () => ({
    journal: {
        get outsideFiles() {
            return held.outsideFiles;
        },
    },
}));

afterEach(() => {
    settings.autoSortJournal = false;
    settings.importExplicitCosts = true;
    settings.reconcileMarksCleared = true;
    settings.journalRows = "auto";
    settings.journalAmounts = "signed";
    settings.journalDetail = false;
    held.outsideFiles = [];
});

describe("COMPONENT JournalSettingsPanel", () => {
    it("is off by default and turns automatic date order on", async () => {
        render(JournalSettingsPanel);
        const toggle = screen.getByTestId("journal-auto-sort") as HTMLInputElement;
        expect(toggle.checked).toBe(false);
        await fireEvent.click(toggle);
        expect(settings.autoSortJournal).toBe(true);
    });

    it("writes imported costs out by default, and saves turning it off", async () => {
        render(JournalSettingsPanel);
        const toggle = screen.getByTestId("journal-explicit-costs") as HTMLInputElement;
        expect(toggle.checked).toBe(true);
        await fireEvent.click(toggle);
        expect(settings.importExplicitCosts).toBe(false);
    });

    it("marks reconciled entries cleared by default, and saves turning it off", async () => {
        render(JournalSettingsPanel);
        const toggle = screen.getByTestId("journal-reconcile-clears") as HTMLInputElement;
        expect(toggle.checked).toBe(true);
        await fireEvent.click(toggle);
        expect(settings.reconcileMarksCleared).toBe(false);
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

    it("says nothing about outside files when the journal reads none", () => {
        render(JournalSettingsPanel);
        expect(screen.queryByTestId("journal-outside-files")).toBeNull();
    });

    it("names the files the journal reads outside its folder", () => {
        held.outsideFiles = ["../shared/rules.journal", "shared.journal"];
        render(JournalSettingsPanel);
        expect(screen.getByTestId("journal-outside-files").textContent).toBe("Reads 2 files outside this folder: ../shared/rules.journal, shared.journal");
    });

    it("says `1 file` for one", () => {
        held.outsideFiles = ["/Volumes/Shared/prices.journal"];
        render(JournalSettingsPanel);
        expect(screen.getByTestId("journal-outside-files").textContent).toBe("Reads 1 file outside this folder: /Volumes/Shared/prices.journal");
    });

    it("lists the first five and counts the rest", () => {
        held.outsideFiles = ["../a.journal", "../b.journal", "../c.journal", "../d.journal", "../e.journal", "../f.journal", "../g.journal"];
        render(JournalSettingsPanel);
        expect(screen.getByTestId("journal-outside-files").textContent).toBe(
            "Reads 7 files outside this folder: ../a.journal, ../b.journal, ../c.journal, ../d.journal, ../e.journal and 2 more"
        );
    });
});
