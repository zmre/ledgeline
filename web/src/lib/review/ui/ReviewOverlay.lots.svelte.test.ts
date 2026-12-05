// Plan 55 WP6: lots on the review card. `L` opens a posting's lot editor
// (date, label, cost); a save sends the lot on its amount with `lotsAsSent`;
// lot tracking's inferred gain leg is listed read-only and never sent.

import {fireEvent, screen, within} from "@testing-library/svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import type {Amount, Posting, Transaction} from "#lib/domain/types.js";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {resetReview, review} from "#lib/stores/review.svelte.js";
import {connectFakeEngine} from "#lib/testing/fakeEngine.js";
import {queueItemWire, queuePageWire, reviewTxnWire, serveReview} from "#lib/testing/reviewFixture.js";
import {card, MOD, mountOverlay, press} from "#lib/testing/reviewOverlay.js";
import {resetReviewLaunch} from "./launch.svelte";

const STYLE = {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: null} as const;
const usd = (cents: bigint): Amount => ({commodity: "$", qty: {m: cents, p: 2}, style: STYLE});
const aapl = (m: bigint): Amount => ({commodity: "AAPL", qty: {m, p: 0}, style: {...STYLE, side: "R", spaced: true, precision: 0}});
const at50 = {commodity: "$", qty: {m: 5000n, p: 2}, per: true};
const leg = (account: string, amounts: Amount[], extra: Partial<Posting> = {}): Posting => ({
    account,
    amounts,
    status: "unmarked",
    comment: "",
    tags: [],
    ...extra,
});

function entry(description: string, postings: Posting[]): Transaction {
    return {index: 1, date: "2026-01-01", status: "unmarked", description, code: "", comment: "", tags: [], postings};
}

/** An opening balance: ten shares at $50, the equity leg left blank. */
const opening = (): Transaction =>
    entry("Opening", [
        leg("assets:broker", [{...aapl(10n), cost: at50}], {
            lot: {role: "acquire", lots: []},
            written: [{...aapl(10n), cost: at50}],
        }),
        leg("expenses:unknown", [usd(-50000n)], {elided: true}),
    ]);

type Body = {edits: {index: number; fingerprint: string; ops: {op: string; transaction?: Record<string, unknown>}[]}[]};

function serve(txn: Transaction): Body[] {
    const bodies: Body[] = [];
    serveReview({
        queue: () => queuePageWire("unknowns", [queueItemWire(txn)]),
        batch: (body) => {
            bodies.push(body as Body);
            return {generation: "g2", edited: body.edits.map(() => reviewTxnWire(txn, {fingerprint: "fp-1-1"}))};
        },
    });
    return bodies;
}

async function save(): Promise<void> {
    card().focus();
    await press("Enter", MOD);
    await review.settled();
}

beforeEach(async () => {
    resetReview();
    resetReviewLaunch();
    await connectFakeEngine();
});
afterEach(() => {
    vi.unstubAllGlobals();
    keymap.reset();
});

describe("COMPONENT ReviewOverlay — lots", () => {
    it("L opens the lot editor on the holding, and a save sends the lot", async () => {
        const bodies = serve(opening());
        await mountOverlay();
        card().focus();
        await press("L");
        const editor = screen.getByTestId("review-lot");
        const date = within(editor).getByLabelText("Lot date for posting 1") as HTMLInputElement;
        expect(document.activeElement).toBe(date);
        await fireEvent.input(date, {target: {value: "2024-03-01"}});
        await fireEvent.input(within(editor).getByLabelText("Lot label for posting 1"), {target: {value: "first"}});
        await save();
        const replace = bodies[0]?.edits[0]?.ops.find((op) => op.op === "replace");
        expect(replace?.transaction).toEqual({
            date: "2026-01-01",
            description: "Opening",
            lotsAsSent: true,
            postings: [
                {
                    account: "assets:broker",
                    amount: {
                        commodity: "AAPL",
                        quantity: {mantissa: "10", places: 0},
                        cost: {kind: "unit", amount: {commodity: "$", quantity: {mantissa: "5000", places: 2}}},
                        lot: {date: "2024-03-01", label: "first"},
                    },
                },
                {account: "expenses:unknown"},
            ],
        });
    });

    it("offers a lot on a holding's row, not on a money row, and Remove takes it off", async () => {
        serve(opening());
        await mountOverlay();
        const add = screen.getAllByTestId("review-add-lot");
        expect(add.map((button) => (button as HTMLButtonElement).disabled)).toEqual([false, true]);
        await fireEvent.click(add[0]);
        expect(screen.getByTestId("review-lot")).toBeTruthy();
        await fireEvent.click(screen.getByRole("button", {name: "Remove the lot on posting 1"}));
        expect(screen.queryByTestId("review-lot")).toBeNull();
    });

    it("lists lot tracking's inferred gain read-only, and never sends it", async () => {
        const sale = entry("Sell", [
            leg("assets:broker", [{...aapl(-4n), cost: {...at50, qty: {m: 7000n, p: 2}}}], {
                lot: {role: "dispose", lots: []},
                written: [{...aapl(-4n), cost: {...at50, qty: {m: 7000n, p: 2}}}],
            }),
            leg("expenses:unknown", [usd(28000n)]),
            leg("revenues:gain", [usd(-8000n)], {lot: {role: "gain", generated: true, lots: []}}),
        ]);
        const bodies = serve(sale);
        await mountOverlay();
        expect(screen.getAllByTestId("review-posting")).toHaveLength(2);
        const generated = screen.getByTestId("review-generated");
        expect(generated.textContent).toContain("revenues:gain");
        expect(generated.textContent).toContain("realised gain, inferred by lot tracking");
        await fireEvent.input(screen.getByLabelText("Amount for posting 2"), {target: {value: "281"}});
        await save();
        const replace = bodies[0]?.edits[0]?.ops.find((op) => op.op === "replace");
        const postings = (replace?.transaction?.postings ?? []) as {account: string}[];
        expect(postings.map((posting) => posting.account)).toEqual(["assets:broker", "expenses:unknown"]);
    });
});
