// The list inside a page that scrolls too (Insights open on a laptop): a cursor
// move brings the page along, and the list's own scroll survives its rows being
// swapped. jsdom has no layout, so the boxes are stood in for; the real layout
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
const ROW_HEIGHT = 40;
/** The list's height now, and what watches the boxes' sizes: each for a test to call. */
let listHeight = LIST_HEIGHT;
let watchers: (() => void)[] = [];
/** Where the list starts on the page, and how far down the page is. */
let listTop = 0;
let page = 0;
const scrollBy = vi.fn(({top}: {top: number}) => (page += top));

beforeEach(async () => {
    await showRows(TXNS);
    vi.stubGlobal(
        "ResizeObserver",
        class {
            constructor(private readonly callback: ResizeObserverCallback) {}
            observe(target: Element): void {
                watchers.push(() => this.callback([{target} as ResizeObserverEntry], this as unknown as ResizeObserver));
            }
            unobserve(): void {}
            disconnect(): void {}
        }
    );
    page = 0;
    listHeight = LIST_HEIGHT;
    watchers = [];
    scrollBy.mockClear();
    vi.stubGlobal("innerHeight", WINDOW);
    vi.stubGlobal("scrollBy", scrollBy);
    Object.defineProperty(HTMLElement.prototype, "clientWidth", {configurable: true, get: () => 1024});
    Object.defineProperty(HTMLElement.prototype, "clientHeight", {
        configurable: true,
        get(this: HTMLElement) {
            return this.closest("table") === null ? listHeight : ROW_HEIGHT;
        },
    });
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(() => new DOMRect(0, listTop - page, 1024, listHeight));
});

afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    Reflect.deleteProperty(HTMLElement.prototype, "clientWidth");
    Reflect.deleteProperty(HTMLElement.prototype, "clientHeight");
    keymap.reset();
});

const press = (key: string): void => void keymap.handle(new KeyboardEvent("keydown", {key, cancelable: true}));

const scroller = (): HTMLElement => {
    const box = document.querySelector("table")?.parentElement;
    if (!box) throw new Error("no list");
    return box;
};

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

    it("REGRESSION: keeps the cursor on screen when a resize also scrolls the page", async () => {
        listTop = 100;
        render(TransactionTable);
        watchers.forEach((run) => run());
        for (let i = 0; i < 10; i += 1) press("j");
        await tick();
        expect(scroller().scrollTop).toBe(0);

        // A shorter window, a shorter panel above the list, and so a page the
        // browser scrolls back a little: it says so before the sizes are read.
        vi.stubGlobal("innerHeight", 400);
        listHeight = 200;
        vi.stubGlobal("scrollY", 3);
        window.dispatchEvent(new Event("resize"));
        window.dispatchEvent(new Event("scroll"));
        await tick();
        watchers.forEach((run) => run());
        await tick();

        expect(scroller().scrollTop).toBeGreaterThan(0);
    });

    it("REGRESSION: G reaches the end though the browser cut the scroll while the rows were swapped", async () => {
        listTop = 100;
        render(TransactionTable);

        press("G");
        const wanted = scroller().scrollTop;
        expect(wanted).toBeGreaterThan(0);
        // What WebKit does while the new rows go in, with no scroll event yet.
        scroller().scrollTop = wanted - 500;
        await tick();
        await tick();

        expect(scroller().scrollTop).toBe(wanted);
    });
});
