// The list inside a page that scrolls too (Insights open on a laptop): a cursor
// move brings the page along. jsdom has no layout, so the boxes are stood in for; the real layout
// is `e2e/journalHeight.e2e.ts`.

import {render} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {dec} from "#lib/domain/money.js";
import type {Amount, AmountStyle, ISODate, Transaction} from "#lib/domain/types.js";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {showRows} from "#lib/testing/journalViewFixture.js";
import TransactionTable from "./TransactionTable.svelte";

const style: AmountStyle = {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]};
const usd = (cents: number): Amount => ({commodity: "$", qty: dec(cents, 2), style});

const TXNS: Transaction[] = Array.from({length: 60}, (_, i) => ({
    index: i + 1,
    date: `2026-07-${String(28 - Math.floor(i / 3)).padStart(2, "0")}` as ISODate,
    status: "unmarked",
    code: "",
    description: `Row ${i + 1}`,
    comment: "",
    tags: [],
    postings: [
        {account: "expenses:misc", amounts: [usd(1000)], status: "unmarked", comment: "", tags: []},
        {account: "assets:bank:checking", amounts: [usd(-1000)], status: "unmarked", comment: "", tags: []},
    ],
}));

const WINDOW = 800;
const LIST_HEIGHT = 600;
/** Where the list starts on the page, and how far down the page is. */
let listTop = 0;
let page = 0;
const scrollBy = vi.fn(({top}: {top: number}) => (page += top));

beforeEach(async () => {
    await showRows(TXNS);
    vi.stubGlobal(
        "ResizeObserver",
        class {
            observe(): void {}
            unobserve(): void {}
            disconnect(): void {}
        }
    );
    page = 0;
    scrollBy.mockClear();
    vi.stubGlobal("innerHeight", WINDOW);
    vi.stubGlobal("scrollBy", scrollBy);
    Object.defineProperty(HTMLElement.prototype, "clientWidth", {configurable: true, get: () => 1024});
    Object.defineProperty(HTMLElement.prototype, "clientHeight", {configurable: true, get: () => LIST_HEIGHT});
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(() => new DOMRect(0, listTop - page, 1024, LIST_HEIGHT));
});

afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    Reflect.deleteProperty(HTMLElement.prototype, "clientWidth");
    Reflect.deleteProperty(HTMLElement.prototype, "clientHeight");
    keymap.reset();
});

const press = (key: string): void => void keymap.handle(new KeyboardEvent("keydown", {key, cancelable: true}));

describe("COMPONENT TransactionTable in a scrolling page", () => {
    it("scrolls the page to the list when the cursor's row is below the window", async () => {
        listTop = 790;
        render(TransactionTable);

        press("j");
        await tick();

        expect(scrollBy).toHaveBeenCalledTimes(1);
        expect(page).toBe(790);
    });

    it("leaves the page alone when the row is already on screen", async () => {
        listTop = 100;
        render(TransactionTable);

        press("j");
        await tick();

        expect(scrollBy).not.toHaveBeenCalled();
    });
});
