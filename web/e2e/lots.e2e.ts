// E2E for lots (plan 55 WP6) against the REAL stack: the engine serving a
// scratch copy of fixtures/lots-e2e/books.journal on :5089
// (playwright.config.ts webServer) with the built SPA in front.
//
// Fixture facts (hledger 2.0 `print`, `bal --lots`; pinned by
// crates/ledgeline-server/tests/lots_endpoints.rs):
//   - AAPL is tracked FIFO: 10 @ $50 (opening, 2026-01-02), 10 @ $60
//     (2026-02-02); the 2026-03-02 sale of 15 @ $70 takes all of the first lot
//     and 5 of the second, and hledger infers a $250 gain to revenues:gain.
//   - Held after: 5 AAPL from 2026-02-02 at $60, priced $80 → $400 value,
//     $100 unrealised, $50 realised from that lot.
//   - VTI (5 @ $200) has a `commodity VTI` directive and no lots: tag.
//
// The spec WRITES (a lot on the opening balance, a lots: tag on VTI); the
// scratch copy is staged fresh on every run.

import {expect, test} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const API_URL = "http://127.0.0.1:5089";
const FIXED_NOW = new Date(2026, 3, 15, 12, 0, 0); // local 2026-04-15

test.beforeEach(async ({page}) => {
    await page.clock.setFixedTime(FIXED_NOW);
    await page.addInitScript(
        ([url, token]) => {
            if (localStorage.getItem("ledgeline.settings.v1") === null) {
                localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token, journalDetail: true}));
            }
        },
        [API_URL, API_TOKEN]
    );
});

test.describe.configure({mode: "serial"});

test("lots: the notice once, and the sale's inferred gain leg in the journal", async ({page}) => {
    await page.goto("/?preset=all&q=Sell%20some%20Apple");
    const notice = page.getByTestId("lots-notice");
    await expect(notice).toContainText("This book uses lots.");
    await notice.getByRole("button", {name: "Got it"}).click();
    await expect(notice).toHaveCount(0);

    // The sale expands to its posting lines: the gain is inferred, not written.
    await expect(page.getByTestId("posting-lot-inferred")).toHaveCount(1);
    const lines = page.getByTestId("posting-line");
    await expect(lines.filter({hasText: "revenues:gain"})).toContainText("$-250.00");
    await expect(lines.filter({hasText: "assets:broker"})).toContainText("2 lots:");

    await page.reload();
    await expect(page.getByTestId("posting-line").first()).toBeVisible();
    await expect(page.getByTestId("lots-notice")).toHaveCount(0);
});

test("lots: L shows the lots held, with their gains", async ({page}) => {
    await page.goto("/holdings?gain=all");
    await expect(page.getByTestId("holding-AAPL")).toBeVisible();
    await page.keyboard.press("Shift+L");
    const lot = page.getByTestId("holdings-lot");
    await expect(lot).toHaveCount(1);
    await expect(lot).toContainText("2026-02-02");
    await expect(lot).toContainText("$400.00");
    await expect(lot).toContainText("$100.00");
    await expect(page.getByTestId("holdings-realised")).toContainText("$250.00");
    await page.keyboard.press("Shift+L");
    await expect(page.getByTestId("holdings-table")).toBeVisible();
});

test("lots: T tracks a holding's lots by the chosen method", async ({page}) => {
    await page.goto("/holdings?gain=all");
    const vti = page.getByTestId("holding-VTI");
    await expect(vti).toBeVisible();
    // Put the cursor on VTI, then T.
    for (let tries = 0; tries < 4 && (await vti.getAttribute("aria-current")) !== "true"; tries += 1) await page.keyboard.press("j");
    await expect(vti).toHaveAttribute("aria-current", "true");
    // `T` is live once the engine's write probe has answered (layout, async);
    // under a loaded run that can land after the cursor does, so retry the key.
    const dialog = page.getByTestId("track-lots-dialog");
    await expect(async () => {
        await page.keyboard.press("Shift+T");
        await expect(dialog).toBeVisible({timeout: 500});
    }).toPass({timeout: 10_000});
    await expect(dialog.getByTestId("track-lots-commodity")).toHaveValue("VTI");
    await dialog.getByTestId("track-lots-method").selectOption("HIFO");
    await dialog.getByTestId("track-lots-save").click();
    await expect(dialog).toHaveCount(0);
    await expect(vti).toContainText("HIFO");
});

test("lots: L in the editor dates the opening balance's lot", async ({page}) => {
    await page.goto("/?preset=all&q=Opening%20balances");
    const row = page.locator("tbody tr[data-txn]").first();
    await expect(row).toContainText("Opening balances");
    await page.keyboard.press("j");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("review-overlay")).toBeVisible();
    // The card takes focus a beat after the overlay shows; a key before that
    // has no card to act on (review.e2e.ts waits the same way).
    await expect(page.getByRole("article", {name: /Opening balances/})).toBeFocused();
    await page.keyboard.press("Shift+L");
    const lot = page.getByTestId("review-lot");
    await expect(lot.getByLabel("Lot date for posting 1")).toBeFocused();
    await lot.getByLabel("Lot date for posting 1").fill("2024-03-01");
    await lot.getByLabel("Lot label for posting 1").fill("first");
    await page.keyboard.press("ControlOrMeta+Enter");
    await expect(page.getByTestId("review-overlay")).toHaveCount(0);

    // Written as `10 AAPL {2024-03-01, "first", $50.00}`: the posting line says so.
    await expect(page.getByTestId("posting-line").filter({hasText: "assets:broker"})).toContainText('{2024-03-01, "first", $50.00}');
});
