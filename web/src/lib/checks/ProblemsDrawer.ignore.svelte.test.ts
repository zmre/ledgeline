// Hiding problems from the drawer: "Ignore…" on a transaction's warning or
// info (this check there, or every check on that entry), the "N hidden · Show"
// footer, the cutoff control with its confirm step and "Use closing date", and
// the Retry a failed list load offers instead of a spinner that never stops.

import {fireEvent, render, screen, within} from "@testing-library/svelte";
import {beforeEach, describe, expect, it, vi} from "vitest";
import type {Problem} from "#lib/checks/engine.js";
import type {HiddenProblems} from "#lib/api/journalViewDecode.js";

interface Api {
    ignoreProblem: ReturnType<typeof vi.fn>;
    ignoreProblemsThrough: ReturnType<typeof vi.fn>;
}

const api: Api = {
    ignoreProblem: vi.fn(() => Promise.resolve({generation: "g2", value: "pending"})),
    ignoreProblemsThrough: vi.fn(() => Promise.resolve({generation: "g2", through: "2025-12-31"})),
};
const write = vi.fn(async (action: (client: Api) => Promise<unknown>) => ({ok: true, value: await action(api)}));
const retry = vi.fn(() => Promise.resolve());

const NONE: HiddenProblems = {count: 0, byTag: 0, byDate: 0, through: null, closedThrough: null};
const state = {
    problems: [] as Problem[],
    drawerOpen: true,
    canEdit: true,
    hidden: NONE,
    showHidden: false,
    listError: null as string | null,
    listLoading: false,
    /** The badge's count, when it should differ from the list held. */
    count: null as number | null,
};

vi.mock("$app/navigation", () => ({goto: vi.fn()}));
vi.mock("$app/paths", () => ({resolve: (path: string) => path}));
vi.mock("$app/state", () => ({page: {url: new URL("http://localhost/")}}));
vi.mock("#lib/stores/filters.svelte.js", () => ({
    filters: {value: {from: null, to: null}, setRange: vi.fn()},
}));
vi.mock("#lib/stores/editing.svelte.js", () => ({
    editing: {
        get canEdit() {
            return state.canEdit;
        },
        write,
    },
}));
vi.mock("#lib/stores/matches.svelte.js", () => ({matches: {openFor: vi.fn(), unlinkFrom: vi.fn(), busy: false}}));
vi.mock("#lib/stores/problems.svelte.js", () => ({
    problems: {
        get all() {
            return state.problems;
        },
        get count() {
            return state.count ?? state.problems.filter((problem) => problem.hidden === undefined).length;
        },
        get drawerOpen() {
            return state.drawerOpen;
        },
        set drawerOpen(open: boolean) {
            state.drawerOpen = open;
        },
        get hidden() {
            return state.hidden;
        },
        get showHidden() {
            return state.showHidden;
        },
        set showHidden(show: boolean) {
            state.showHidden = show;
        },
        get listError() {
            return state.listError;
        },
        get listLoading() {
            return state.listLoading;
        },
        get generation() {
            return "g1";
        },
        retry,
        requestFocus: vi.fn(),
    },
}));

const {default: ProblemsDrawer} = await import("./ProblemsDrawer.svelte");

const PENDING: Problem = {
    txnIndex: 12,
    date: "2025-04-02",
    description: "CORNER SHOP",
    rule: "pending",
    severity: "warning",
    message: "transaction is marked pending (!)",
};
const UNBALANCED: Problem = {...PENDING, txnIndex: 13, rule: "unbalanced", severity: "error", message: "does not balance"};
const NEGATIVE: Problem = {txnIndex: null, account: "assets:bank", rule: "negative-cash", severity: "warning", message: "cash balance is negative"};

function show(problems: Problem[], options: Partial<typeof state> = {}): void {
    Object.assign(state, {drawerOpen: true, canEdit: true, hidden: NONE, showHidden: false, listError: null, listLoading: false, count: null}, options);
    state.problems = problems;
    render(ProblemsDrawer);
}

beforeEach(() => {
    write.mockClear();
    retry.mockClear();
    api.ignoreProblem.mockClear();
    api.ignoreProblemsThrough.mockClear();
});

describe("COMPONENT ProblemsDrawer — Ignore…", () => {
    it("offers this check, or every check, on a transaction's warning", async () => {
        show([PENDING]);
        await fireEvent.click(screen.getByTestId("problem-ignore-open"));
        const rule = screen.getByTestId("problem-ignore-rule");
        expect(document.activeElement).toBe(rule);
        await fireEvent.click(rule);
        await vi.waitFor(() => expect(api.ignoreProblem).toHaveBeenCalledWith({tindex: 12, rule: "pending", generation: "g1"}));
    });

    it("hides every check on the entry with a null rule", async () => {
        show([PENDING]);
        await fireEvent.click(screen.getByTestId("problem-ignore-open"));
        await fireEvent.click(screen.getByTestId("problem-ignore-all"));
        await vi.waitFor(() => expect(api.ignoreProblem).toHaveBeenCalledWith({tindex: 12, rule: null, generation: "g1"}));
    });

    it("closes the choices on Escape", async () => {
        show([PENDING]);
        await fireEvent.click(screen.getByTestId("problem-ignore-open"));
        await fireEvent.keyDown(screen.getByTestId("problem-ignore-rule"), {key: "Escape"});
        expect(screen.queryByTestId("problem-ignore-rule")).toBeNull();
        expect(screen.getByTestId("problem-ignore-open")).toBeDefined();
    });

    it("says why a write failed", async () => {
        write.mockResolvedValueOnce({ok: false, failure: {kind: "conflict", message: "the journal changed"}} as never);
        show([PENDING]);
        await fireEvent.click(screen.getByTestId("problem-ignore-open"));
        await fireEvent.click(screen.getByTestId("problem-ignore-rule"));
        expect((await screen.findByRole("alert")).textContent).toContain("the journal changed");
    });

    it("never offers it for an error, an account finding, a file finding, a hidden one or a read-only journal", () => {
        // A file finding's warning is still not hideable here: there is no entry
        // header to write its `problems:` tag on.
        const csv: Problem = {txnIndex: null, rule: "csv-include", severity: "warning", message: "books.journal:3: This book includes CSV data"};
        show([UNBALANCED, NEGATIVE, csv, {...PENDING, txnIndex: 14, hidden: "tag"}], {showHidden: true});
        expect(screen.getByText(csv.message)).toBeDefined();
        expect(screen.queryByTestId("problem-ignore-open")).toBeNull();
        document.body.innerHTML = "";
        show([PENDING], {canEdit: false});
        expect(screen.queryByTestId("problem-ignore-open")).toBeNull();
    });
});

describe("COMPONENT ProblemsDrawer — hidden findings", () => {
    it("counts them in the footer and toggles showing them", async () => {
        show([PENDING], {hidden: {...NONE, count: 3, byTag: 2, byDate: 1}});
        expect(screen.getByTestId("problems-hidden-count").textContent).toBe("3 hidden");
        const toggle = screen.getByTestId("problems-show-hidden");
        expect(toggle.textContent?.trim()).toBe("Show");
        await fireEvent.click(toggle);
        expect(state.showHidden).toBe(true);
    });

    it("marks a hidden finding with why", () => {
        show([PENDING, {...PENDING, txnIndex: 15, hidden: "date"}], {showHidden: true, hidden: {...NONE, count: 1, byDate: 1}});
        expect(screen.getByTestId("problem-hidden").textContent).toContain("cutoff");
    });

    it("says nothing is left to show when everything is hidden", () => {
        show([], {hidden: {...NONE, count: 2, byTag: 2}});
        expect(screen.getByText("No problems to show.")).toBeDefined();
        expect(screen.getByTestId("problems-hidden-count").textContent).toBe("2 hidden");
    });
});

describe("COMPONENT ProblemsDrawer — cutoff", () => {
    it("asks before setting a date", async () => {
        show([PENDING]);
        await fireEvent.click(screen.getByTestId("problems-cutoff-set"));
        const input = screen.getByTestId("problems-cutoff-date") as HTMLInputElement;
        await fireEvent.input(input, {target: {value: "2025-12-31"}});
        await fireEvent.click(screen.getByTestId("problems-cutoff-next"));
        expect(screen.getByTestId("problems-cutoff-confirm").textContent).toContain("2025-12-31");
        expect(api.ignoreProblemsThrough).not.toHaveBeenCalled();
        await fireEvent.click(screen.getByTestId("problems-cutoff-save"));
        await vi.waitFor(() => expect(api.ignoreProblemsThrough).toHaveBeenCalledWith("2025-12-31"));
    });

    it("uses the closing date in one click, then confirms", async () => {
        show([PENDING], {hidden: {...NONE, closedThrough: "2026-03-31"}});
        await fireEvent.click(screen.getByTestId("problems-cutoff-closed"));
        expect(screen.getByTestId("problems-cutoff-confirm").textContent).toContain("2026-03-31");
        await fireEvent.click(screen.getByTestId("problems-cutoff-save"));
        await vi.waitFor(() => expect(api.ignoreProblemsThrough).toHaveBeenCalledWith("2026-03-31"));
    });

    it("clears a set cutoff without asking", async () => {
        show([PENDING], {hidden: {...NONE, count: 1, byDate: 1, through: "2025-12-31"}});
        expect(screen.getByTestId("problems-cutoff-value").textContent).toBe("2025-12-31");
        await fireEvent.click(screen.getByTestId("problems-cutoff-clear"));
        await vi.waitFor(() => expect(api.ignoreProblemsThrough).toHaveBeenCalledWith(null));
    });

    it("only shows the date on a read-only journal", () => {
        show([PENDING], {canEdit: false, hidden: {...NONE, through: "2025-12-31"}});
        expect(screen.getByTestId("problems-cutoff-value").textContent).toBe("2025-12-31");
        expect(screen.queryByTestId("problems-cutoff-set")).toBeNull();
        expect(screen.queryByTestId("problems-cutoff-clear")).toBeNull();
    });
});

describe("COMPONENT ProblemsDrawer — a failed list", () => {
    it("says so and retries instead of spinning", async () => {
        // The badge knows there are 4, but the list never came.
        show([], {count: 4, listError: "engine unreachable"});
        expect(screen.queryByRole("status")).toBeNull();
        expect(screen.getByTestId("problems-list-error").textContent).toContain("engine unreachable");
        await fireEvent.click(screen.getByTestId("problems-retry"));
        expect(retry).toHaveBeenCalledOnce();
    });

    it("says the findings on screen are old when a re-read failed, and retries", async () => {
        retry.mockClear();
        show([PENDING], {listError: "engine unreachable"});
        const failed = screen.getByTestId("problems-refresh-failed");
        expect(failed.textContent).toContain("Couldn't refresh: engine unreachable");
        expect(screen.getByTestId("problem-group-count").textContent).toBe("1");
        await fireEvent.click(within(failed).getByRole("button", {name: "Retry"}));
        expect(retry).toHaveBeenCalledOnce();
    });

    it("still spins while a first load is in flight", () => {
        show([], {count: 4, listLoading: true});
        expect(screen.getByRole("status").textContent).toContain("Loading findings");
    });
});
