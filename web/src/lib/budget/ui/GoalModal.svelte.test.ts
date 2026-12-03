// The goal modal's plan-54 controls: Remove for an existing goal, and a period
// picker for one that can move to a rule of another period.
//
// What is pinned is what the modal offers and what it hands back. Which change
// that becomes (`set`/`move`) is `target.ts`'s, and is tested there.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {describe, expect, it, vi} from "vitest";
import type {BudgetGoal, BudgetRule, GoalDraft, GoalSubmission} from "#lib/budget/types.js";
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

function mount(draft: GoalDraft, budgeted = false) {
    const onSubmit = vi.fn<(submission: GoalSubmission) => void>();
    const onRemove = vi.fn<() => void>();
    render(GoalModal, {
        props: {
            draft,
            accountNames: ["expenses:gym"],
            reference: null,
            referenceView: "loading" as const,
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
