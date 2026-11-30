// Swipe cards on a touch-only phone (plan 51 phase 4): below `md`, with no
// fine pointer, the invoice and customer lists are cards that swipe
// (packages/ui's SwipeCard, the map in #lib/rowSwipes.ts), and a step that
// needs a page's dialog opens it there through `?do=`. Every dialog is
// cancelled, so this only reads. Its own "swipe" project runs before
// "pages", whose invoices.e2e sends the draft 108 for good; over the accrual
// fixture as invoices.e2e.ts (105 sent and open, 108 a draft).
//
// The suite's own browser (Chromium: CI installs no other) with mobile
// emulation (`isMobile` + `hasTouch`, as Playwright's phone devices), which
// reports no fine pointer, as a phone has none. Checked by hand in WebKit
// too (2026-11-29); pinning WebKit here failed CI, which has no WebKit. A finger is synthetic pointer events
// with `pointerType: "touch"` (Playwright's touchscreen only taps); the
// gesture arithmetic is packages/ui's swipe.test.ts.

import {expect, test, type Locator, type Page} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const FIXED_NOW = new Date(2026, 10, 17, 12, 0, 0); // local 2026-11-17, the fixture's clock

test.use({viewport: {width: 393, height: 852}, hasTouch: true, isMobile: true});

async function visit(page: Page, path: string): Promise<void> {
    await page.clock.setFixedTime(FIXED_NOW);
    await page.goto(`${path}#token=${API_TOKEN}`);
}

/** A finger dragged `dx` px sideways across `card`'s moving layer, then lifted. */
async function swipe(card: Locator, dx: number): Promise<void> {
    const layer = card.locator('[data-testid="swipe-card"] > [role="presentation"]');
    await layer.evaluate(async (el, dx) => {
        const box = el.getBoundingClientRect();
        const y = box.top + box.height / 2;
        const x0 = dx < 0 ? box.right - 30 : box.left + 30;
        const fire = (type: string, x: number): void => {
            el.dispatchEvent(
                new PointerEvent(type, {bubbles: true, cancelable: true, pointerId: 7, pointerType: "touch", isPrimary: true, clientX: x, clientY: y})
            );
        };
        fire("pointerdown", x0);
        for (let i = 1; i <= 8; i++) {
            await new Promise((resolve) => setTimeout(resolve, 16));
            fire("pointermove", x0 + (dx * i) / 8);
        }
        fire("pointerup", x0 + dx);
    }, dx);
}

const invoiceCard = (page: Page, number: string): Locator => page.locator(`[data-testid="invoice-card"][data-number="${number}"]`);

test.describe("swipe cards (touch, 393 px)", () => {
    test("the invoice list is cards; a swipe left reveals the row's actions, one card at a time", async ({page}) => {
        await visit(page, "/app/invoices");
        await expect(invoiceCard(page, "105")).toBeVisible();
        await expect(page.getByTestId("invoice-list")).toHaveCount(0);

        await swipe(invoiceCard(page, "108"), -200);
        await expect(invoiceCard(page, "108").getByRole("button")).toHaveText(["Edit", "Delete…"]);
        await swipe(invoiceCard(page, "105"), -200);
        await expect(invoiceCard(page, "108").getByRole("button")).toHaveCount(0);

        // Void… opens the editor's own confirmation, and the URL forgets the ask.
        await invoiceCard(page, "105").getByRole("button", {name: "Void invoice 105"}).click();
        await expect(page.getByTestId("confirm-void")).toBeVisible();
        await expect(page).toHaveURL(/\/app\/invoices\/105\/edit$/);
        await page.getByTestId("confirm-void").getByRole("button", {name: "Cancel"}).click();
        await expect(page.getByTestId("confirm-void")).toHaveCount(0);
    });

    test("a swipe right on a draft asks to send it", async ({page}) => {
        await visit(page, "/app/invoices");
        await swipe(invoiceCard(page, "108"), 200);
        await expect(page.getByTestId("confirm-send")).toBeVisible();
        await expect(page).toHaveURL(/\/app\/invoices\/108\/edit$/);
        await page.getByTestId("confirm-send").getByRole("button", {name: "Cancel"}).click();
    });

    test("a tap still opens the invoice", async ({page}) => {
        await visit(page, "/app/invoices");
        await invoiceCard(page, "105").getByText("$8,350.00").tap();
        await expect(page).toHaveURL(/\/app\/invoices\/105$/);
    });

    test("a customer card swipes right for New invoice, and left for Edit", async ({page}) => {
        await visit(page, "/app/customers");
        const contoso = page.locator('[data-testid="customer-card"][data-path="customers/Contoso.md"]');
        await swipe(contoso, -200);
        await contoso.getByRole("button", {name: "Edit Contoso"}).click();
        await expect(page.getByTestId("customer-page")).toHaveAttribute("data-mode", "edit");

        await visit(page, "/app/customers");
        await swipe(page.locator('[data-testid="customer-card"][data-path="customers/Contoso.md"]'), 200);
        await expect(page).toHaveURL(/\/app\/new\?customer=Contoso$/);
    });
});

test.describe("with a mouse (393 px)", () => {
    test.use({hasTouch: false, isMobile: false});

    test("the lists stay tables", async ({page}) => {
        await visit(page, "/app/invoices");
        await expect(page.getByTestId("invoice-list")).toBeVisible();
        await expect(page.getByTestId("invoice-card")).toHaveCount(0);
    });
});
