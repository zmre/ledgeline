// The journal's Export menu: each item runs its format's export, and a
// failure shows as a dismissible toast.

import {render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {describe, expect, it, vi} from "vitest";
import ExportMenu from "./ExportMenu.svelte";

describe("COMPONENT ExportMenu", () => {
    it("runs the export the item names", async () => {
        const runXlsx = vi.fn(() => Promise.resolve());
        const runJournal = vi.fn(() => Promise.resolve());
        render(ExportMenu, {runXlsx, runJournal});
        screen.getByTestId("journal-export-hledger").click();
        await tick();
        expect(runJournal).toHaveBeenCalledTimes(1);
        expect(runXlsx).not.toHaveBeenCalled();
        await vi.waitFor(() => expect(screen.getByTestId("journal-export-menu").className).not.toContain("btn-disabled"));
        screen.getByTestId("journal-export-xlsx").click();
        await tick();
        expect(runXlsx).toHaveBeenCalledTimes(1);
    });

    it("says so when an export fails", async () => {
        render(ExportMenu, {runXlsx: () => Promise.resolve(), runJournal: () => Promise.reject(new Error("engine said no"))});
        screen.getByTestId("journal-export-hledger").click();
        await vi.waitFor(() => expect(screen.getByText("Export failed: engine said no")).toBeTruthy());
        screen.getByRole("button", {name: "Dismiss"}).click();
        await tick();
        expect(screen.queryByText("Export failed: engine said no")).toBeNull();
    });
});
