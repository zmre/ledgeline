// The swipe map per list row (plan 51 phase 4): what a finger offers for each
// invoice status and each customer, as pure data.
import {describe, expect, it, vi} from "vitest";
import {customerSwipe, EDITOR_STEPS, invoiceSwipe, requestedStep, swipeActions, VIEW_STEPS, type RowSwipe} from "./rowSwipes";

const doc = (status: string | null, open = true) => ({number: "105", title: "2026-11-10 Customer X Invoice 105", status, open});
const steps = <S extends string>(s: RowSwipe<S>) => ({
    leading: s.leading?.step ?? null,
    trailing: s.trailing.map((t) => t.step),
    longPress: s.longPress,
    destructive: s.trailing.filter((t) => t.destructive === true).map((t) => t.step),
});

describe("invoiceSwipe", () => {
    it("a draft: right sends it, left edits or deletes it (destructive)", () => {
        expect(steps(invoiceSwipe(doc("draft", false)))).toEqual({leading: "send", trailing: ["edit", "delete"], longPress: "edit", destructive: ["delete"]});
    });

    it("sent and still owed: right shares its PDF, left edits or voids it (destructive)", () => {
        expect(steps(invoiceSwipe(doc("sent", true)))).toEqual({leading: "share", trailing: ["edit", "void"], longPress: "edit", destructive: ["void"]});
    });

    it("sent and paid: right opens it, left edits, shares or voids it", () => {
        expect(steps(invoiceSwipe(doc("sent", false)))).toEqual({
            leading: "open",
            trailing: ["edit", "share", "void"],
            longPress: "edit",
            destructive: ["void"],
        });
    });

    it("void: right opens it, nothing to reveal, a long press opens it too", () => {
        expect(steps(invoiceSwipe(doc("void", false)))).toEqual({leading: "open", trailing: [], longPress: "open", destructive: []});
    });

    it("no status: right opens it, left edits it", () => {
        expect(steps(invoiceSwipe(doc(null, false)))).toEqual({leading: "open", trailing: ["edit"], longPress: "edit", destructive: []});
    });

    it("names the invoice for VoiceOver, by number or else by title", () => {
        expect(invoiceSwipe(doc("draft")).trailing.map((t) => t.ariaLabel)).toEqual(["Edit invoice 105", "Delete draft invoice 105"]);
        expect(invoiceSwipe({...doc("sent"), number: null}).leading?.ariaLabel).toBe("Share the PDF of 2026-11-10 Customer X Invoice 105");
    });
});

describe("customerSwipe", () => {
    const billing = (email: string | null) => ({note: "customers/Contoso.md", name: "Contoso", email, phone: null, address: null});

    it("right starts an invoice, left edits or emails them; a long press opens them", () => {
        expect(steps(customerSwipe({title: "Contoso", billing: billing("ap@contoso.example")}))).toEqual({
            leading: "new-invoice",
            trailing: ["edit", "email"],
            longPress: "open",
            destructive: [],
        });
    });

    it("offers no Email without a billing address", () => {
        expect(customerSwipe({title: "Contoso", billing: billing(null)}).trailing.map((t) => t.step)).toEqual(["edit"]);
        expect(customerSwipe({title: "Contoso", billing: billing("  ")}).trailing.map((t) => t.step)).toEqual(["edit"]);
    });
});

describe("requestedStep", () => {
    it("answers only the steps a page knows", () => {
        expect(requestedStep(new URLSearchParams("do=send"), EDITOR_STEPS)).toBe("send");
        expect(requestedStep(new URLSearchParams("do=share"), EDITOR_STEPS)).toBeNull();
        expect(requestedStep(new URLSearchParams("do=share"), VIEW_STEPS)).toBe("share");
        expect(requestedStep(new URLSearchParams(""), VIEW_STEPS)).toBeNull();
    });
});

describe("swipeActions", () => {
    it("hands each step to the runner, with its label, tone, testid and haptic flag", () => {
        const run = vi.fn();
        const actions = swipeActions(invoiceSwipe(doc("draft")), run, "invoice-swipe");
        expect(actions.leading).toMatchObject({label: "Send…", tone: "success", testid: "invoice-swipe-send"});
        expect(actions.trailing.map((a) => [a.label, a.destructive ?? false])).toEqual([
            ["Edit", false],
            ["Delete…", true],
        ]);
        actions.leading?.run();
        actions.trailing[1].run();
        actions.onLongPress?.();
        expect(run.mock.calls).toEqual([["send"], ["delete"], ["edit"]]);
    });
});
