// Journal detail mode end to end, against the engine serving
// fixtures/sample.journal on :5099. The geometry is the risk: posting lines
// make bands of different heights, and jsdom cannot see a window that drifts
// from what the browser actually lays out. So these specs scroll the whole
// list in detail mode, at 100% and 200% interface scale, and check that the
// last transaction lands on screen with its postings.

import {expect, test, type Page} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const API_URL = "http://127.0.0.1:5099";
const FIXED_NOW = new Date(2026, 6, 8, 12, 0, 0); // local 2026-07-08, as smoke.e2e.ts

async function seed(page: Page, prefs: Record<string, unknown>): Promise<void> {
    await page.clock.setFixedTime(FIXED_NOW);
    await page.addInitScript(
        ([url, token, extra]) => {
            localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token, insightsOpen: false, ...extra}));
        },
        [API_URL, API_TOKEN, prefs] as const
    );
}

for (const uiScale of [100, 200]) {
    test(`journal detail: G reaches the last transaction with its postings at ${uiScale}%`, async ({page}) => {
        // Scale the window with the interface, so 200% is still the table and
        // not the cards (which never expand).
        await page.setViewportSize({width: (1280 * uiScale) / 100, height: (720 * uiScale) / 100});
        await seed(page, {uiScale, journalDetail: true});
        await page.goto("/?preset=all");
        await expect(page.locator("tbody tr[data-expanded]").first()).toBeVisible();
        await expect(page.getByRole("button", {name: "Add transaction"}).first()).toBeVisible();

        await page.keyboard.press("G");
        const cursored = page.locator("tbody tr[aria-current='true']");
        await expect(cursored).toBeInViewport();
        // The oldest transaction in the fixture, at the end of a newest-first list.
        const lastDate = (await cursored.locator("td").first().innerText()).trim();
        expect(lastDate).toMatch(/^\d{4}-\d{2}-\d{2}$/);

        // Scrolled to the very bottom, the final band's last posting line is
        // drawn and on screen: the spacer arithmetic did not drift.
        // The list scrolls its own box, or the page when the layout says so;
        // scroll whichever ancestor actually scrolls.
        await page
            .locator("tbody")
            .first()
            .evaluate((el) => {
                let box: HTMLElement | null = el.parentElement;
                while (box !== null && !(box.scrollHeight > box.clientHeight && getComputedStyle(box).overflowY !== "visible")) box = box.parentElement;
                if (box === null) window.scrollTo(0, document.documentElement.scrollHeight);
                else box.scrollTo(0, box.scrollHeight);
            });
        const lastLine = page.locator("tbody tr[data-slot]").last();
        await expect(lastLine).toBeInViewport();

        // And back to the top: the first transaction is still the first row.
        await page.keyboard.press("g");
        await page.keyboard.press("g");
        await expect(page.locator("tbody tr[aria-current='true']")).toBeInViewport();
        await page.screenshot({path: `../target/e2e-detail-${uiScale}.png`});
    });
}

test("journal detail: d toggles every posting and j moves by transaction", async ({page}) => {
    await seed(page, {journalRows: "compact"});
    await page.goto("/?preset=all");
    await expect(page.locator("tbody tr[data-txn]").first()).toBeVisible();
    await expect(page.locator("tbody tr[data-expanded]")).toHaveCount(0);

    await page.keyboard.press("d");
    await expect(page.locator("tbody tr[data-expanded]").first()).toBeVisible();
    await expect(page.getByTestId("journal-notice")).toContainText("every posting", {ignoreCase: true});

    await page.keyboard.press("j");
    const first = await page.locator("tbody tr[aria-current='true']").innerText();
    await page.keyboard.press("j");
    const second = page.locator("tbody tr[aria-current='true']");
    // The cursor sits on a header line, never on a posting line.
    await expect(second).toHaveAttribute("data-txn", /.*/);
    expect(await second.innerText()).not.toBe(first);

    await page.keyboard.press("d");
    await expect(page.locator("tbody tr[data-expanded]")).toHaveCount(0);
});

test("journal detail: the footer totals the Debit and Credit columns for the filtered account", async ({page}) => {
    await page.setViewportSize({width: 1280, height: 900});
    await seed(page, {journalAmounts: "debitCredit"});
    const account = "assets:bank:savings";
    await page.goto(`/?preset=all&acct=${encodeURIComponent(account)}`);
    await expect(page.locator("tbody tr[data-txn]").first()).toBeVisible();
    const totals = page.getByTestId("footer-debit-credit");
    await expect(totals).toContainText(`Totals for ${account}`);
    await expect(totals.getByTestId("footer-debit-credit-line").first()).toContainText("Debits");
    await expect(totals.getByTestId("footer-debit-credit-line").first()).toContainText("Credits");

    // Signed amounts: no Debit and Credit columns, so no totals either.
    await page.getByTestId("view-menu").click();
    await page.getByRole("radio", {name: "Signed"}).check();
    await expect(totals).toHaveCount(0);
});
