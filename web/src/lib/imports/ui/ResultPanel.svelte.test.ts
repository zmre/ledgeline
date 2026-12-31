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
        arrival: null,
        arrivalFailed: null,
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

describe("COMPONENT ResultPanel — what the rules file left out", () => {
    it("says so when the count couldn't be made, and that the import was written", () => {
        show({...commit({inOrder: true, moves: [], sorted: 0}), arrivalFailed: "main.journal can't be read"});
        const said = screen.getByTestId("arrival-failed").textContent;
        expect(said).toContain("The import was written");
        expect(said).toContain("main.journal can't be read");
    });

    it("says which details of the file the journal doesn't have", () => {
        const none = {inFile: 0, inBooks: 0, joined: 0, matched: 0, skipped: 0, missing: 0};
        show({
            ...commit({inOrder: true, moves: [], sorted: 0} as unknown as CommitResult["ordering"]),
            arrival: {
                transactions: {...none, inFile: 3, inBooks: 3},
                notes: {...none, inFile: 1, missing: 1},
                checkNumbers: none,
                classes: none,
                missing: [{part: "note", line: 7, text: "spring order", date: "2025-06-03", payee: "Fernwood Dairy", earlier: false}],
                missingTotal: 1,
                missingEarlier: 0,
                leftOut: [],
                balances: [],
            },
        });
        expect(screen.getByTestId("imports-unused").textContent).toContain("The rules file doesn't use 1 memo, so your journal doesn't have it.");
    });
});

describe("COMPONENT ResultPanel — a reconciled period", () => {
    it("says what the import did to it", () => {
        const message = "assets:checking: this adds entries dated up to Jan 17, 2026, when you reconciled this account.";
        show({...commit({inOrder: true, moves: [], sorted: 0}), corrected: [{account: "assets:checking", date: "2026-01-17", message}]});
        expect(screen.getByTestId("imports-corrected").textContent).toBe(message);
    });

    it("names each statement of an account", () => {
        const corrected = ["2026-01-17", "2026-02-17"].map((date) => ({account: "assets:checking", date, message: `Dated up to ${date}.`}));
        show({...commit({inOrder: true, moves: [], sorted: 0}), corrected});
        expect(screen.getAllByTestId("imports-corrected")).toHaveLength(2);
    });
});
