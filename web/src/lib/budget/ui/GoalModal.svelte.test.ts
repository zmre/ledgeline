// The goal modal's controls: Remove for an existing goal, and a period
// picker for one that can move to a rule of another period.
//
// What is pinned is what the modal offers and what it hands back. Which change
// that becomes (`set`/`move`) is `target.ts`'s, and is tested there.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {amountInputProblem, setInputMarks} from "#lib/api/editMapping.js";
import type {AccountReference, BudgetGoal, BudgetRule, GoalDraft, GoalSubmission} from "#lib/budget/types.js";
import GoalModal from "./GoalModal.svelte";

function goal(over: Partial<BudgetGoal> = {}): BudgetGoal {
    return {
        index: 0,
        line: 2,
        account: "expenses:gym",
        unbalanced: true,
        amount: null,
        entry: {commodity: "$", value: {m: 50n, p: 0}},
        inverted: false,
        annual: null,
        locked: null,
        ...over,
    };
}

function rule(goals: BudgetGoal[]): BudgetRule {
    return {block: 0, line: 1, period: {raw: "monthly", simple: "monthly"}, description: "household budget", locked: null, goals};
}

function editing(over: Partial<BudgetGoal> = {}): GoalDraft {
    const edited = goal(over);
    return {goal: edited, rule: rule([edited]), journalId: "main.journal", period: "monthly", account: edited.account, amount: "50"};
}

const ADDING: GoalDraft = {goal: null, rule: null, journalId: "main.journal", period: "monthly", account: "", amount: ""};

function mount(draft: GoalDraft, budgeted = false, reference: AccountReference | null = null) {
    const onSubmit = vi.fn<(submission: GoalSubmission) => void>();
    const onRemove = vi.fn<() => void>();
    render(GoalModal, {
        props: {
            draft,
            accountNames: ["expenses:gym"],
            reference,
            referenceView: reference === null ? ("loading" as const) : ("data" as const),
            styles: new Map(),
            saving: false,
            error: null,
            isBudgeted: () => budgeted,
            destination: (period: string) => `Saved in 2026/budget.journal (${period})`,
            onAccountChange: () => {},
            onSubmit,
            onRemove,
            onCancel: () => {},
        },
    });
    return {onSubmit, onRemove};
}

describe("COMPONENT GoalModal", () => {
    it("offers Remove only for an existing goal", () => {
        mount(ADDING);
        expect(screen.queryByTestId("goal-remove")).toBeNull();
    });

    it("removes only after the inline confirm, and Keep backs out", async () => {
        const {onRemove} = mount(editing());
        await fireEvent.click(screen.getByTestId("goal-remove"));
        expect(onRemove).not.toHaveBeenCalled();

        await fireEvent.click(screen.getByText("Keep"));
        expect(screen.queryByTestId("goal-confirm-remove")).toBeNull();

        await fireEvent.click(screen.getByTestId("goal-remove"));
        await fireEvent.click(screen.getByTestId("goal-confirm-remove"));
        expect(onRemove).toHaveBeenCalledOnce();
    });

    it("lets an (account) goal change period, and submits the new one", async () => {
        const {onSubmit} = mount(editing());
        const select = screen.getByLabelText("How often");
        await fireEvent.change(select, {target: {value: "yearly"}});
        await fireEvent.submit(select.closest("form")!);
        expect(onSubmit).toHaveBeenCalledWith(expect.objectContaining({period: "yearly", account: "expenses:gym"}));
    });

    it("says which file the save touches, following the period", async () => {
        mount(editing());
        expect(screen.getByTestId("goal-destination").textContent).toBe("Saved in 2026/budget.journal (monthly)");
        await fireEvent.change(screen.getByLabelText("How often"), {target: {value: "yearly"}});
        expect(screen.getByTestId("goal-destination").textContent).toBe("Saved in 2026/budget.journal (yearly)");
    });

    it("keeps a balancing posting's period fixed", () => {
        mount(editing({unbalanced: false}));
        expect(screen.queryByLabelText("How often")).toBeNull();
        expect(screen.getByText("Monthly")).toBeTruthy();
    });

    it("holds Save when the new period's rule already budgets the account", () => {
        mount(editing(), true);
        expect(screen.getByTestId("goal-duplicate")).toBeTruthy();
        expect((screen.getByText("Save").closest("button") as HTMLButtonElement).disabled).toBe(true);
    });
});

describe("COMPONENT GoalModal — the history beside the amount", () => {
    const history = (account: string, interval: string): AccountReference => ({
        account,
        interval,
        inverted: true,
        periods: [],
        average: new Map(),
        averagedPeriods: 0,
    });

    it("shows it, and the income hint, for the account and period on the form", () => {
        mount(editing({account: "income:salary"}), false, history("income:salary", "monthly"));
        expect(screen.getByTestId("reference-strip").textContent).toContain("income:salary");
        expect(screen.getByText(/This is an income account/)).toBeDefined();
    });

    it("shows neither for the account or period asked about before", () => {
        mount(editing(), false, history("income:salary", "monthly"));
        expect(screen.getByTestId("reference-strip").textContent).not.toContain("income:salary");
        expect(screen.queryByText(/This is an income account/)).toBeNull();
    });

    it("waits for the new period's figures after How often changes", async () => {
        mount(editing(), false, history("expenses:gym", "monthly"));
        expect(screen.getByTestId("reference-strip").textContent).toContain("expenses:gym");
        await fireEvent.change(screen.getByLabelText("How often"), {target: {value: "yearly"}});
        expect(screen.getByTestId("reference-strip").textContent).not.toContain("expenses:gym");
    });
});

describe("COMPONENT GoalModal — the amount's decimal mark", () => {
    afterEach(() => setInputMarks(new Map(), "$"));

    it("reads a goal in its own commodity's mark, whatever the journal's is", async () => {
        setInputMarks(
            new Map([
                ["$", {decimalPoint: "."}],
                ["EUR", {decimalPoint: ","}],
            ]),
            "$"
        );
        const draft = editing({entry: {commodity: "EUR", value: {m: 1250n, p: 3}}});
        const {onSubmit} = mount({...draft, amount: "1,250"});
        await fireEvent.submit(screen.getByLabelText("Amount").closest("form")!);
        expect(onSubmit).toHaveBeenCalledWith(expect.objectContaining({value: {m: 1250n, p: 3}}));
    });

    it("says why an amount can't be read", async () => {
        mount(editing());
        await fireEvent.input(screen.getByLabelText("Amount"), {target: {value: "12,34,5"}});
        expect(screen.getByTestId("goal-amount-problem").textContent).toBe(amountInputProblem("12,34,5"));
    });
});
