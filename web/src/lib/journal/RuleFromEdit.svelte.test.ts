// The rule a quick edit makes: the review card's builder in a dialog of its
// own. What the builder itself does is tested with the review card.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import type {EditResult} from "#lib/api/editFailure.js";
import {decodeReviewItem} from "#lib/api/reviewDecode.js";
import {ruleChoice} from "#lib/review/journalRules.js";
import {unsavedNow} from "#ui/lockedBooks/unsaved.js";
import {lastChange} from "#lib/stores/lastChange.svelte.js";
import {queueItemWire, txnFixture} from "#lib/testing/reviewFixture.js";
import type {RuleDraft} from "./followUps.svelte";
import RuleFromEdit from "./RuleFromEdit.svelte";

const FILE = {account1: "assets:checking", family: "card", familySize: 1, year: null, reasons: [], fields: ["date", "description"], matchField: "description"};
const {item} = decodeReviewItem(JSON.parse(JSON.stringify({generation: "g1", item: queueItemWire(txnFixture(3, "BAKERY 44"), {key: "bakery"})})));
const save = vi.fn<(rulesId: string, rule: unknown) => Promise<EditResult>>();
const offer = {keys: "A", label: "Also change 2 like it", run: () => {}, dismissed: () => {}};

function draftWith(needsChoice: boolean): RuleDraft {
    const candidates = ["card.csv.rules", ...(needsChoice ? ["other.csv.rules"] : [])].map((rulesId) => ({
        ...FILE,
        rulesId,
        label: rulesId,
        recommended: !needsChoice,
    }));
    const choice = ruleChoice({index: 3, needsChoice, candidates}, {preview: () => new Promise(() => {}), save});
    if (choice === null) throw new Error("no choice");
    return {item, change: {description: null, accounts: new Map([["expenses:unknown", "expenses:food"]])}, choice, offers: [offer]};
}

/** The dialog as the page shows it: closing takes its draft away. */
function show(needsChoice = false): {closed: () => boolean} {
    let closed = false;
    const view = render(RuleFromEdit, {
        draft: draftWith(needsChoice),
        onClose: () => {
            closed = true;
            void view.rerender({draft: null as unknown as RuleDraft});
        },
    });
    return {closed: () => closed};
}

beforeEach(() => {
    save.mockReset().mockResolvedValue({ok: true});
    lastChange.reset();
});
afterEach(() => lastChange.reset());

describe("COMPONENT RuleFromEdit", () => {
    it("is one Enter from done when the file is known, and says where the rule went", async () => {
        const dialog = show();
        expect(screen.getByRole("heading").textContent).toBe("Always do this for BAKERY");
        expect(document.activeElement).toBe(screen.getByTestId("journal-rule-save"));
        await fireEvent.submit(screen.getByTestId("journal-rule"));
        await vi.waitFor(() => expect(lastChange.notice?.text).toBe("Rule added to card.csv.rules"));
        expect(dialog.closed()).toBe(true);
        expect(save.mock.calls[0]?.[0]).toBe("card.csv.rules");
        // The other offer outlives the dialog.
        expect(lastChange.notice?.offers).toEqual([offer]);
        expect(lastChange.notice?.undo).toBeNull();
    });

    it("is asked about before the books are locked, for as long as it is open", () => {
        const {unmount} = render(RuleFromEdit, {draft: draftWith(false), onClose: () => {}});
        expect(unsavedNow().map((edit) => edit.what)).toEqual(["the rule"]);
        unmount();
        expect(unsavedNow()).toEqual([]);
    });

    it("asks for the file first when it is not known", async () => {
        const dialog = show(true);
        expect(document.activeElement).toBe(screen.getByTestId("review-rule-file-select"));
        await fireEvent.submit(screen.getByTestId("journal-rule"));
        await tick();
        expect(save).not.toHaveBeenCalled();
        expect(dialog.closed()).toBe(false);
        expect(screen.getByTestId("review-rule-save-error").textContent).toContain("choose a rules file");
    });

    it("stays open with the reason when the rule is refused, and closes on Escape", async () => {
        save.mockResolvedValue({ok: false, failure: {kind: "conflict", message: "the file changed"}});
        const dialog = show();
        await fireEvent.submit(screen.getByTestId("journal-rule"));
        await vi.waitFor(() => expect(screen.getByTestId("review-rule-save-error").textContent).toContain("the file changed"));
        expect(dialog.closed()).toBe(false);
        await fireEvent.keyDown(screen.getByTestId("review-rule-pattern"), {key: "Escape"});
        expect(dialog.closed()).toBe(true);
        expect(lastChange.notice).toBeNull();
    });
});
