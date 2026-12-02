// E2E for the Subscriptions report tab against the REAL stack: the ledgeline
// engine serving fixtures/sample.journal on :5099 (playwright.config.ts
// webServer) with the built SPA in front.
//
// The detection window is anchored to the BROWSER's today, which the pinned
// clock fixes at 2026-07-08 — so the trailing 24 months are a stable
// 2024-07-08 → 2026-07-08 and these numbers do not rot with real time.
//
// In that window the sample journal's genuine recurring charges are:
//   - monthly: rent at its current $1,875 lease price, Netflix $15.49, Spotify
//     at its risen $11.99 (it was $10.99 until 2025-04) and Apple iCloud+
//     $2.99 = $1,905.47/mo, $22,865.64/yr
//   - annual: Amazon Prime, $139.00 on 2024-08-14 and 2025-08-14
//     ($11.58/mo, next due 2026-08-14)
// Ironworks Gym charged $39.00 monthly until it was cancelled after 2025-10,
// so it is not a live subscription and must not be listed. Its variable-amount
// utilities, its grocery runs, and the payroll-tax withholding on its
// paychecks are all correctly excluded.

import {expect, test} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const API_URL = "http://127.0.0.1:5099";
const FIXED_NOW = new Date(2026, 6, 8, 12, 0, 0); // local 2026-07-08

test.beforeEach(async ({page}) => {
    await page.clock.setFixedTime(FIXED_NOW);
    await page.addInitScript(
        ([url, token]) => {
            localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token}));
        },
        [API_URL, API_TOKEN]
    );
});

test("subscriptions: has its own tab and lists recurring charges", async ({page}) => {
    await page.goto("/reports");

    // It is a peer of the other reports, not part of the Insights dashboard.
    await page.getByRole("tab", {name: "Subscriptions"}).click();
    await expect(page.getByTestId("subscriptions-panel")).toBeVisible();
    await expect(page.getByTestId("insights-dashboard")).toHaveCount(0);
    await expect(page.getByTestId("subscriptions-panel")).toContainText("2024-07-08");

    const monthly = page.getByTestId("subs-box-monthly");
    await expect(monthly).toContainText("Oakview Properties");
    await expect(monthly).toContainText("$1,875.00");
    await expect(monthly).toContainText("Netflix");
    // Spotify at its CURRENT price, after the 2025-04 rise.
    await expect(monthly).toContainText("Spotify");
    await expect(monthly).toContainText("$11.99");
    await expect(monthly).toContainText("Apple");
    await expect(monthly).not.toContainText("Acme Corp");
    await expect(monthly).not.toContainText("Safeway");
    // Cancelled after 2025-10, so it has dropped off.
    await expect(monthly).not.toContainText("Ironworks");

    // Amazon Prime is the one annual charge.
    const annual = page.getByTestId("subs-box-annual");
    await expect(annual).toContainText("Amazon");
    await expect(annual).toContainText("$139.00");
    await expect(annual).toContainText("2026-08-14");
});

test("subscriptions: each box totals its charges per month and per year", async ({page}) => {
    await page.goto("/reports?tab=subs");

    // $1,875.00 + $15.49 + $11.99 + $2.99 = $1,905.47/mo, × 12 = $22,865.64/yr.
    const total = page.getByTestId("subs-box-monthly-total");
    await expect(total).toContainText("$1,905.47/mo");
    await expect(total).toContainText("$22,865.64/yr");

    // Amazon Prime alone: $139.00/yr, $139.00 / 12 = $11.58/mo.
    const annualTotal = page.getByTestId("subs-box-annual-total");
    await expect(annualTotal).toContainText("$11.58/mo");
    await expect(annualTotal).toContainText("$139.00/yr");
});

test("subscriptions: clicking a charge opens the journal filtered to that payee", async ({page}) => {
    await page.goto("/reports?tab=subs");

    await page
        .getByTestId("subs-box-monthly")
        .getByRole("link", {name: /Oakview Properties/})
        .click();

    // Lands on the journal, searching that payee across all dates.
    await expect(page).toHaveURL(/[?&]q=Oakview\+Properties/);
    await expect(page).toHaveURL(/[?&]preset=all/);
    await expect(page.getByLabel("Search transactions")).toHaveValue("Oakview Properties");

    // The filter really applied: all dates, and far fewer than the journal's 280
    // transactions — just this subscription's own charges. 25 rather than the 24
    // the detector matched, because "all dates" reaches back past the 24-month
    // detection window to the very first rent payment.
    const footer = page.locator("footer");
    await expect(footer).toContainText("all dates");
    await expect(footer).toContainText("25 transactions");
    await expect(page.locator("tbody tr").first()).toContainText("Oakview Properties");
});

test("subscriptions: the tab round-trips through the URL", async ({page}) => {
    await page.goto("/reports");
    await page.getByRole("tab", {name: "Subscriptions"}).click();
    await expect(page).toHaveURL(/tab=subs/);

    await page.reload();
    await expect(page.getByTestId("subscriptions-panel")).toBeVisible();
});
