// The keyboard, end to end. This is the suite's first keyboard interaction —
// every other spec drives the app with click/fill — so it is also where the
// pattern gets set.
//
// It exists for the assertions jsdom structurally cannot make:
//   - Real chord timing, against real timers (the clock is frozen for `Date`,
//     but `setTimeout` keeps running).
//   - `toBeFocused`, which needs a real focus model.
//   - `toBeInViewport`, which needs layout — and is the only way to prove the
//     virtualized table's cursor reveal actually reveals anything.
//   - Tab traversal, which is the anti-keyboard-trap guarantee.

import {expect, test, type Page} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const API_URL = "http://127.0.0.1:5099";
const FIXED_NOW = new Date(2026, 6, 8, 12, 0, 0); // local 2026-07-08

test.beforeEach(async ({page}) => {
    await page.clock.setFixedTime(FIXED_NOW);
    await page.addInitScript(
        ([url, token]) => {
            // `insightsOpen: false` is load-bearing, not tidiness. It defaults to
            // TRUE, and at this viewport (1280x720) the expanded charts panel
            // fills the journal's `calc(100dvh - 7rem)` container — squeezing the
            // table to a sliver and leaving the totals footer over the toolbar,
            // so "Add transaction" is not clickable and a cursored row is not in
            // the browser viewport. That is a real layout problem, but it is a
            // pre-existing one about chart sizing; these are keyboard tests and
            // should fail for keyboard reasons.
            localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token, insightsOpen: false}));
        },
        [API_URL, API_TOKEN]
    );
});

/**
 * Wait until the journal table is really on screen.
 *
 * NOT `footer` containing "transactions": the footer renders during loading with
 * a count of 0, so "0 transactions" satisfies that immediately — before the
 * table has mounted and registered its keymap layer. A key pressed then goes
 * nowhere, and the test fails looking like a broken binding.
 */
async function journalReady(page: Page): Promise<void> {
    await expect(page.locator("tbody tr[data-txn]").first()).toBeVisible();
}

/** Wait until a route has hydrated enough for the window key listener to be live. */
async function reportsReady(page: Page): Promise<void> {
    await expect(page.getByRole("tab", {name: "Balance Sheet"})).toBeVisible();
}

test.describe("global keys", () => {
    test("g then j navigates to the journal", async ({page}) => {
        await page.goto("/reports");
        await expect(page).toHaveTitle("Ledgeline — Reports");

        await page.keyboard.press("g");
        await page.keyboard.press("j");

        await expect(page).toHaveTitle("Ledgeline — Journal");
    });

    test("a half-typed chord shows itself and then goes away", async ({page}) => {
        // An armed prefix is the app's only modal state; a swallowed keystroke
        // with nothing on screen is indistinguishable from a broken app.
        await page.goto("/");
        await journalReady(page);

        await page.keyboard.press("g");
        await expect(page.getByTestId("chord-indicator")).toBeVisible();

        await page.keyboard.press("Escape");
        await expect(page.getByTestId("chord-indicator")).toBeHidden();
    });

    test("? opens help, Escape closes it and returns focus", async ({page}) => {
        // Shift+Slash rather than "?": Playwright's press("?") produces
        // layout-dependent `key` values.
        await page.goto("/");
        await journalReady(page);

        await page.keyboard.press("Shift+Slash");
        const help = page.getByTestId("key-help");
        await expect(help).toBeVisible();
        // Generated from the live registry, so this proves registration too.
        await expect(help).toContainText("Go to Journal");
        await expect(help).toContainText("Next transaction");

        await page.keyboard.press("Escape");
        await expect(help).toBeHidden();
    });

    test("the help sheet lists the keys of the page it was opened on", async ({page}) => {
        // Context scoping, visible: report tab digits exist only on /reports.
        await page.goto("/reports");
        await reportsReady(page);

        await page.keyboard.press("Shift+Slash");

        await expect(page.getByTestId("key-help")).toContainText("Balance Sheet");
    });

    test("digits switch report tabs", async ({page}) => {
        await page.goto("/reports?tab=insights");
        await reportsReady(page);

        await page.keyboard.press("2");

        await expect(page.getByRole("tab", {name: "Balance Sheet"})).toHaveAttribute("aria-selected", "true");
    });

    test("g then p navigates to projections, where digits switch its readings", async ({page}) => {
        await page.goto("/");
        await journalReady(page);

        await page.keyboard.press("g");
        await page.keyboard.press("p");

        await expect(page).toHaveURL(/\/projections/);
        const runway = page.getByRole("tab", {name: "Runway"});
        await expect(runway).toBeVisible();

        await page.keyboard.press("2");
        await expect(page.getByRole("tab", {name: "Balance sheet"})).toHaveAttribute("aria-selected", "true");
        await page.keyboard.press("4");
        await expect(page.getByRole("tab", {name: "Cash flow"})).toHaveAttribute("aria-selected", "true");
        await page.keyboard.press("1");
        await expect(runway).toHaveAttribute("aria-selected", "true");
    });
});

test.describe("the typing guard", () => {
    test("/ focuses the search box, and does not type a slash into it", async ({page}) => {
        // The value assertion is the preventDefault-before-run() ordering bug,
        // which is invisible in jsdom because nothing there types.
        await page.goto("/");
        await journalReady(page);

        await page.keyboard.press("/");

        const search = page.getByLabel("Search transactions");
        await expect(search).toBeFocused();
        await expect(search).toHaveValue("");
    });

    test("j types a j into the search box instead of moving the cursor", async ({page}) => {
        // The whole basis of a non-modal keymap, end to end. jsdom's focus model
        // is approximate enough that this is worth proving in a real browser.
        await page.goto("/");
        await journalReady(page);
        await page.keyboard.press("/");

        await page.keyboard.type("j");

        await expect(page.getByLabel("Search transactions")).toHaveValue("j");
        await expect(page.locator("[aria-current='true']")).toHaveCount(0);
    });

    test("Escape leaves the search box without clearing what was typed", async ({page}) => {
        await page.goto("/");
        await journalReady(page);
        await page.keyboard.press("/");
        await page.keyboard.type("plumber");

        await page.keyboard.press("Escape");

        await expect(page.getByLabel("Search transactions")).not.toBeFocused();
        await expect(page.getByLabel("Search transactions")).toHaveValue("plumber");
    });
});

test.describe("the journal cursor", () => {
    test("j moves the cursor down the table", async ({page}) => {
        await page.goto("/");
        await journalReady(page);

        await page.keyboard.press("j");
        await expect(page.locator("[aria-current='true']")).toHaveCount(1);

        const first = await page.locator("[aria-current='true']").getAttribute("data-txn");
        await page.keyboard.press("j");

        expect(await page.locator("[aria-current='true']").getAttribute("data-txn")).not.toBe(first);
    });

    test("G reaches the last row AND scrolls it into view", async ({page}) => {
        // THE assertions jsdom can never make, decomposed into the three links
        // in the chain — because `toBeInViewport` alone conflates the cursor's
        // scroll arithmetic with the page's layout, and when it fails it cannot
        // say which one broke.
        await page.goto("/?preset=all");
        await journalReady(page);

        await page.keyboard.press("Shift+G");

        const geometry = await page.evaluate(() => {
            // Anchored to the table, NOT `document.querySelector(".overflow-y-auto")`:
            // the account-tree filter's <ul> carries that class too and renders
            // earlier in the document (it is inside a closed <details>, so it is
            // in the DOM but has no size).
            const scroller = document.querySelector("tbody")?.closest<HTMLElement>(".overflow-y-auto") ?? null;
            const row = document.querySelector("[aria-current='true']");
            return {
                scrollTop: scroller?.scrollTop ?? -1,
                clientHeight: scroller?.clientHeight ?? -1,
                scrollHeight: scroller?.scrollHeight ?? -1,
                renderedRows: document.querySelectorAll("tbody tr[data-txn]").length,
                rowTop: Math.round(row?.getBoundingClientRect().top ?? -1),
                rowBottom: Math.round(row?.getBoundingClientRect().bottom ?? -1),
                viewportHeight: window.innerHeight,
            };
        });

        // 1. The scroller is really a scroller. The whole virtualization scheme
        //    rests on this and nothing else asserts it: an unbounded container
        //    renders every row it has loaded (the sample's 280 transactions
        //    arrive in 200-row blocks), never scrolls, and hides the failure.
        expect(geometry.clientHeight, `scroller not height-bounded: ${JSON.stringify(geometry)}`).toBeLessThan(geometry.scrollHeight);
        // 2. Only a bounded scroller virtualizes, so the row count stays small:
        //    a screenful, far below even one 200-row block.
        expect(geometry.renderedRows, `virtualization off: ${JSON.stringify(geometry)}`).toBeLessThan(185);
        // 3. The reveal arithmetic actually moved it.
        expect(geometry.scrollTop, `reveal did not scroll: ${JSON.stringify(geometry)}`).toBeGreaterThan(0);
        // 4. And the result is on screen, which also proves the sticky-header
        //    headroom is being subtracted.
        await expect(page.locator("[aria-current='true']")).toBeInViewport();
    });

    test("ctrl-d then ctrl-u returns to the same row", async ({page}) => {
        await page.goto("/?preset=all");
        await journalReady(page);
        await page.keyboard.press("j");
        const start = await page.locator("[aria-current='true']").getAttribute("data-txn");

        await page.keyboard.press("Control+d");
        await page.keyboard.press("Control+u");

        expect(await page.locator("[aria-current='true']").getAttribute("data-txn")).toBe(start);
        await expect(page.locator("[aria-current='true']")).toBeInViewport();
    });

    test("Escape clears the cursor", async ({page}) => {
        await page.goto("/");
        await journalReady(page);
        await page.keyboard.press("j");

        await page.keyboard.press("Escape");

        await expect(page.locator("[aria-current='true']")).toHaveCount(0);
    });
});

test.describe("account completion", () => {
    /** The editor (the review card's add mode, plan 32 D36). Everything below is scoped to it. */
    const popup = (page: Page) => page.getByRole("dialog", {name: "Add transaction"});

    /**
     * The first posting's account combobox, by its own label: the account-tree
     * filter's input is labelled "Search accounts", which a loose "Account"
     * match also finds (a hidden input inside a closed <details>).
     */
    const accountField = (page: Page) => popup(page).getByLabel("Account for posting 1", {exact: true});

    const descriptionField = (page: Page) => popup(page).getByLabel("Description", {exact: true});

    /**
     * Open the add card and put the caret in its first account field.
     *
     * Opened with `n` rather than by clicking the toolbar button, because this
     * is a keyboard suite. The dialog assertion keeps a failure here readable
     * as "the editor did not open" rather than as a combobox bug.
     */
    async function openPopup(page: Page): Promise<void> {
        await page.goto("/");
        await journalReady(page);
        // The toolbar button appearing is the signal that `editing.canEdit` has
        // resolved: `n` is gated on it, and pressing before the write probe
        // answers would silently do nothing.
        await expect(page.getByRole("button", {name: "Add transaction"})).toBeVisible();

        await page.keyboard.press("n");
        await expect(popup(page)).toBeVisible();
        // The add card starts in the description (D36).
        await expect(descriptionField(page)).toBeFocused();
        await accountField(page).click();
    }

    test("Tab completes to the shared prefix", async ({page}) => {
        await openPopup(page);
        const account = accountField(page);
        await account.fill("ex");

        await page.keyboard.press("Tab");

        await expect(account).toHaveValue(/^expenses/);
    });

    test("the suggestion list is not clipped by the card", async ({page}) => {
        // The card's body scrolls inside it (`overflow-y: auto`), which per CSS
        // spec computes the other axis to auto too, so an absolutely-positioned
        // popup would be cut off. This is the assertion that the fixed-position
        // portal is doing its job, and it needs real layout.
        await openPopup(page);
        await accountField(page).fill("ex");

        await expect(page.getByRole("listbox")).toBeInViewport();
    });

    test("REGRESSION: Escape closes the suggestions, not the whole transaction", async ({page}) => {
        // The bug: AccountInput was passed no onCancel, so Escape did nothing
        // locally and bubbled to the editor, which closed and discarded
        // everything typed.
        await openPopup(page);
        await descriptionField(page).fill("Plumber");
        await accountField(page).fill("ex");
        await expect(page.getByRole("listbox")).toBeVisible();

        await page.keyboard.press("Escape");

        await expect(page.getByRole("listbox")).toBeHidden();
        await expect(descriptionField(page)).toHaveValue("Plumber");
        await expect(popup(page)).toBeVisible();
    });

    test("Escape walks out: the suggestions, the field, then the card, asking first", async ({page}) => {
        // D31: field → card → close, and a card with edits asks before it is
        // thrown away.
        await openPopup(page);
        await accountField(page).fill("ex");

        await page.keyboard.press("Escape");
        await expect(page.getByRole("listbox")).toBeHidden();
        await page.keyboard.press("Escape");
        await expect(popup(page).getByTestId("review-card")).toBeFocused();
        await page.keyboard.press("Escape");
        await popup(page).getByRole("button", {name: "Discard and close"}).click();

        await expect(popup(page)).toBeHidden();
    });

    test("REGRESSION: Shift+Tab escapes the field rather than cycling", async ({page}) => {
        // The anti-trap guarantee. If Tab is claimed unconditionally there is no
        // way out of this field and the editor becomes a keyboard trap — and only
        // a real browser has focus traversal to prove it against.
        await openPopup(page);
        const account = accountField(page);
        await account.fill("ex");

        await page.keyboard.press("Shift+Tab");

        await expect(account).not.toBeFocused();
    });
});
