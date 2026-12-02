// The import result with the `autoSortJournal` preference on: the engine has
// already re-sorted, so the panel says how many rows moved, offers no manual
// re-sort, and stops scoping Find Matches to the file's tail (the imported
// rows are no longer there).

import {render, screen} from "@testing-library/svelte";
import {describe, expect, it, vi} from "vitest";
import type {CommitResult} from "../importTypes";
import ResultPanel from "./ResultPanel.svelte";

vi.mock("#lib/matching/ui/ImportMatches.svelte", async () => ({default: (await import("#lib/testing/ImportMatchesStub.svelte")).default}));

const MOVE = {date: "2026-01-20", description: "BACK DATED", fromLine: 812, toLine: 540};

function commit(ordering: CommitResult["ordering"]): CommitResult {
    return {
        csvWritten: "import/bank.csv",
        journalWritten: "main.journal",
        imported: 3,
        ordering,
        idMatches: null,
        overrides: 0,
        journalEdited: 0,
    } as CommitResult;
}

function show(result: CommitResult): void {
    render(ResultPanel, {
        view: "data",
        result,
        error: null,
        sorting: false,
        sortMoved: null,
        sortError: null,
        onRetry: () => {},
        onSort: () => {},
    });
}

describe("COMPONENT ResultPanel — automatic date order", () => {
    it("says how many rows the automatic sort moved, and offers no re-sort", () => {
        show(commit({inOrder: true, moves: [], sorted: 2}));
        expect(screen.getByTestId("imports-auto-sorted").textContent).toContain("2 transactions moved");
        expect(screen.queryByTestId("imports-out-of-order")).toBeNull();
        expect(screen.getByTestId("import-matches-since").textContent).toBe("whole journal");
    });

    it("scopes Find Matches to the appended rows when nothing was sorted", () => {
        show(commit({inOrder: true, moves: [], sorted: 0}));
        expect(screen.queryByTestId("imports-auto-sorted")).toBeNull();
        expect(screen.getByTestId("import-matches-since").textContent).toBe("main.journal:3");
    });

    it("points an out-of-order result at the setting", () => {
        show(commit({inOrder: false, moves: [MOVE], sorted: 0}));
        expect(screen.getByTestId("imports-out-of-order")).toBeTruthy();
        expect(screen.getByTestId("imports-auto-sort-link").getAttribute("href")).toContain("/settings?tab=journal");
    });
});
