// The schedule form's two suggesting fields. The rest is AccrualSection's test.
import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {describe, expect, it} from "vitest";
import type {ScheduleDraft} from "../model";
import ScheduleForm from "./ScheduleForm.svelte";

const DRAFT: ScheduleDraft = {
    id: "k3d8w1",
    description: "Customer X",
    party: null,
    txnDate: "2026-11-17",
    start: "2026-11-17",
    term: {months: 12},
    proration: "anniversary",
    contract: null,
    lines: [{sourceAccount: "liabilities:deferred", targetAccount: "", quantity: "-12000.00", commodity: "$"}],
};

/** The form, with each change handed back to it as its parent does. */
function show(accountNames: string[]) {
    const props = {
        draft: DRAFT,
        label: "Schedule A",
        partyKind: "customer" as const,
        sourceDescription: "Invoice",
        accountNames,
        partyNames: ["Fourth Coffee", "Contoso"],
        inferredContract: "new" as const,
        onChange: (next: ScheduleDraft): void => {
            shown.draft = next;
            void view.rerender({draft: next});
        },
    };
    const shown = {draft: DRAFT};
    const view = render(ScheduleForm, {props});
    return {container: view.container, shown};
}

async function press(field: HTMLElement, key: string): Promise<void> {
    await fireEvent.keyDown(field, {key});
    await tick();
}

describe("COMPONENT ScheduleForm", () => {
    it("suggests a few of many accounts, never as a datalist", async () => {
        const many = Array.from({length: 5000}, (_, i) => `revenue:product ${i}`);
        const {container, shown} = show([...many, "revenue:sales"]);
        expect(container.querySelector("datalist")).toBeNull();
        const target = screen.getByTestId("accrual-target");
        await fireEvent.input(target, {target: {value: "rev"}});
        await tick();
        expect(document.querySelectorAll('[role="listbox"] [role="option"]')).toHaveLength(50);

        await fireEvent.input(target, {target: {value: "rev:sal"}});
        await press(target, "ArrowDown");
        await press(target, "Enter");
        expect(shown.draft.lines[0]?.targetAccount).toBe("revenue:sales");
    });

    it("suggests the known customers, and keeps a new name as typed", async () => {
        const {shown} = show([]);
        const party = screen.getByTestId("accrual-party");
        await fireEvent.input(party, {target: {value: "Con"}});
        await press(party, "Enter");
        expect(shown.draft.party).toEqual({kind: "customer", name: "Con"});
        await fireEvent.input(party, {target: {value: "Cont"}});
        await press(party, "ArrowDown");
        await press(party, "Enter");
        expect(shown.draft.party).toEqual({kind: "customer", name: "Contoso"});
    });
});
