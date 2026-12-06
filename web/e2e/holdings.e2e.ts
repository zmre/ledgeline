// E2E for the holdings tab (WP-10) against the REAL stack: hledger-web serving
// fixtures/sample.journal on :5099 (playwright.config.ts webServer) with the
// built SPA in front. Same pinned clock + localStorage seeding as smoke.e2e.ts.
//
// Fixture facts, verified against hledger 1.52 CLI (see plans/09 + 10):
//   - AAPL (name: Apple Inc.): 19.5 sh, basis $4,346.10, P 2026-06-30 $270.25 → $5,269.88
//     (at asOf 2025-01-01: 10 sh — the 5-sh and 4.5-sh buys are 2025-05-20/2026-03-10 —
//     priced by P 2024-09-30 $228.00)
//   - VTI (assets:broker:taxable:vti): 17 sh, remaining basis $4,693.36, P 2026-06-30
//     $310.75 → $5,282.75; first buy is 2025-02-20, so VTI is absent at 2025-01-01
//   - GLD: 5 sh gifted 2025-08-20 with no cost annotation and no P price → null basis,
//     unpriced; NVDA fully sold 2026-01-20 → genuinely gone; TSLA net -2 sh (sold but
//     never bought) → the ENGINE reports it at -$630.00, because the balance sheet
//     values those shares; the UI hides the row and explains it in a note beneath
//   - default scope (GLD in scope) ⇒ totals basis/gain are NULL (honest-totals rule):
//     market value $9,922.63 ($5,282.75 + $5,269.88 − $630.00) with em-dash basis/gain
//     and inline warnings. That total is what makes the portfolio agree with the valued
//     balance sheet (hledger `bal assets:broker … --value=end,'$'` → $17,532.38 w/ cash)

import {expect, test, type Page} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const API_URL = "http://127.0.0.1:5099";
const FIXED_NOW = new Date(2026, 6, 8, 12, 0, 0); // local 2026-07-08

const EM_DASH = "—";

test.beforeEach(async ({page}) => {
    await page.clock.setFixedTime(FIXED_NOW); // Date is fake, timers keep running (URL-sync debounce)
    await page.addInitScript(
        ([url, token]) => {
            localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token}));
        },
        [API_URL, API_TOKEN]
    );
});

function stat(page: Page, title: string) {
    return page.locator('[data-testid="holdings-stats"] .stat', {hasText: title});
}

test("holdings: table shows fixture holdings with honest (null) totals", async ({page}) => {
    await page.goto("/holdings?gain=all");

    // AAPL row: name tag, shares, directive price + date, market value.
    const aapl = page.getByTestId("holding-AAPL");
    await expect(aapl).toContainText("Apple Inc.");
    await expect(page.getByTestId("shares-AAPL")).toHaveText("19.5");
    await expect(aapl).toContainText("$270.25");
    await expect(aapl).toContainText("2026-06-30");
    await expect(aapl).toContainText("$5,269.88");

    // VTI row: shares and average-cost basis after the partial sell.
    const vti = page.getByTestId("holding-VTI");
    await expect(vti).toContainText("Vanguard Total Market");
    await expect(page.getByTestId("shares-VTI")).toHaveText("17");
    await expect(vti).toContainText("$4,693.36");
    await expect(vti).toContainText("$310.75");

    // GLD row present with em-dash basis (gifted without a cost annotation).
    const gld = page.getByTestId("holding-GLD");
    await expect(page.getByTestId("shares-GLD")).toHaveText("5");
    await expect(gld).toContainText(EM_DASH);

    // Fully-sold and negative symbols never render.
    await expect(page.getByTestId("holding-NVDA")).toHaveCount(0);
    await expect(page.getByTestId("holding-TSLA")).toHaveCount(0);

    // Both priced holdings are gainers (AAPL +21.3%, VTI +12.6%): only the
    // gainers list renders — an empty losers list is hidden individually.
    const gainers = page.getByTestId("top-gainers");
    await expect(gainers).toContainText("AAPL");
    await expect(gainers).toContainText("VTI");
    await expect(page.getByTestId("top-losers")).toHaveCount(0);

    // The short TSLA row is hidden from the table but NOT from the totals, so the
    // note under the table is what accounts for the difference between the visible
    // rows ($10,552.63) and the stated total ($9,922.63).
    const hiddenNote = page.getByTestId("holdings-hidden-note");
    await expect(hiddenNote).toContainText("TSLA");
    await expect(hiddenNote).toContainText("$-630.00");

    // Partial totals: GLD (tainted+unpriced) is excluded; cost basis + gain sum the
    // known holdings (AAPL + VTI) and a note names the excluded row. Warnings explain.
    await expect(stat(page, "Market value")).toContainText("$9,922.63");
    await expect(stat(page, "Cost basis")).toContainText("$9,039.46");
    await expect(stat(page, "Unrealized gain %")).toContainText("+16.7%");
    const warnings = page.getByTestId("holdings-warnings");
    await expect(warnings).toContainText("GLD");
    await expect(warnings).toContainText("TSLA");
});

test("holdings: excluding the VTI account removes VTI and shrinks the pie and stats", async ({page}) => {
    await page.goto("/holdings?gain=all");
    await expect(page.getByTestId("holding-VTI")).toBeVisible();

    // Select the VTI account, then flip the mode to exclude — selection is kept.
    await page.locator("summary").filter({hasText: "Accounts"}).click();
    await page.getByRole("checkbox", {name: "vti", exact: true}).check();
    await page.getByRole("button", {name: "All except"}).click();

    await expect(page.getByTestId("holding-VTI")).toHaveCount(0);
    await expect(page.getByTestId("holding-AAPL")).toBeVisible();
    // Excluding only the VTI account leaves the short TSLA in scope, so the total is
    // AAPL $5,269.88 − TSLA $630.00 = $4,639.88 (verified against the live engine).
    await expect(stat(page, "Market value")).toContainText("$4,639.88");
    // Only one priced holding left → the pie loses the slice and gainers/losers hide.
    await expect(page.getByTestId("holdings-pie-legend")).not.toContainText("VTI");
    await expect(page.getByTestId("gainers-losers")).toHaveCount(0);
});

test("holdings: as-of time travel recomputes shares, prices, and warnings", async ({page}) => {
    await page.goto("/holdings?gain=all");
    await expect(page.getByTestId("shares-AAPL")).toHaveText("19.5");

    await page.getByLabel("As of date").fill("2025-01-01");

    // Only the first AAPL buy has happened; the 2024-09-30 P directive prices it.
    await expect(page.getByTestId("shares-AAPL")).toHaveText("10");
    await expect(page.getByTestId("holding-AAPL")).toContainText("$228.00");
    await expect(page.getByTestId("holding-AAPL")).toContainText("2024-09-30");
    // VTI's first buy is 2025-02-20 and GLD arrives 2025-08-20 — neither exists yet.
    await expect(page.getByTestId("holding-VTI")).toHaveCount(0);
    await expect(page.getByTestId("holding-GLD")).toHaveCount(0);
    // Clean scope: totals become real numbers and the warnings disappear.
    await expect(stat(page, "Cost basis")).toContainText("$2,200.00");
    await expect(page.getByTestId("holdings-warnings")).toHaveCount(0);
});

test("holdings: value-over-time trend renders and time-travel shrinks the window", async ({page}) => {
    await page.goto("/holdings?gain=all");
    // Priced holdings exist at the pinned clock → the chart draws.
    await expect(page.getByTestId("holdings-trend")).toBeVisible();

    // Time-travel before any position was opened: nothing is held yet → empty-state copy, no chart.
    await page.getByLabel("As of date").fill("2024-01-01");
    await expect(page.getByTestId("holdings-empty")).toBeVisible();
});

test("holdings: the period drives the chart's window and survives the URL", async ({page}) => {
    await page.goto("/holdings");
    const heading = page.locator("h3", {hasText: "Value over time"});
    // The default period is the last 12 months, and the chart follows it.
    await expect(heading).toContainText("last 12 months");
    await expect(page.getByLabel("Gain period")).toHaveValue("12mo");

    await page.getByLabel("Gain period").selectOption("all");
    await expect(heading).toContainText("all time");
    await expect(page).toHaveURL(/gain=all/);

    await page.getByLabel("Gain period").selectOption("1wk");
    await expect(heading).toContainText("last 7 days");
    await expect(page.getByRole("columnheader", {name: /^Unrealized \(1wk\)/})).toBeVisible();
    await expect(page.getByRole("columnheader", {name: /^Realized \(1wk\)/})).toBeVisible();
    await expect(page).toHaveURL(/gain=1wk/);

    // A reload restores the period from the URL.
    await page.reload();
    await expect(heading).toContainText("last 7 days");
    await expect(page.getByLabel("Gain period")).toHaveValue("1wk");

    await page.getByLabel("Gain period").selectOption("all");
    await expect(heading).toContainText("all time");
    await expect(page.getByTestId("holdings-trend")).toBeVisible();

    // The benchmark picker is offered, and nothing is compared until asked.
    await expect(page.getByTestId("benchmark-picker")).toBeVisible();
    await expect(page.getByTestId("holdings-trend-legend")).toHaveCount(0);
});

/**
 * Plan 47 A1: Value / Performance, and Compare being Performance-only.
 * Nothing is ticked, so no benchmark (and no Yahoo request) is involved.
 */
test("holdings: the chart switches between Value and Performance, and Compare opens on Performance", async ({page}) => {
    await page.goto("/holdings?gain=all");
    const value = page.getByTestId("chart-view-value");
    const perf = page.getByTestId("chart-view-perf");
    await expect(page.locator("h3", {hasText: "Value over time"})).toBeVisible();
    await expect(value).toHaveAttribute("aria-pressed", "true");
    await expect(page).not.toHaveURL(/view=/);

    await perf.click();
    await expect(page.locator("h3", {hasText: "Performance"})).toBeVisible();
    await expect(perf).toHaveAttribute("aria-pressed", "true");
    await expect(page).toHaveURL(/view=perf/);

    // A reload restores the view; `v` flips it back, and the default leaves the URL.
    await page.reload();
    await expect(perf).toHaveAttribute("aria-pressed", "true");
    await page.locator("body").press("v");
    await expect(value).toHaveAttribute("aria-pressed", "true");
    await expect(page).not.toHaveURL(/view=/);

    // Compare from Value switches to Performance and opens the picker.
    await page.getByTestId("benchmark-compare").click();
    await expect(perf).toHaveAttribute("aria-pressed", "true");
    await expect(page.getByTestId("benchmark-picker")).toHaveAttribute("open", "");
    await expect(page.getByText("total return since the chart's first point")).toBeVisible();
    await expect(page).toHaveURL(/view=perf/);
});

/**
 * The "Update prices" button, rendered — and deliberately NOT pressed.
 *
 * What this covers is the one thing the component tests cannot: that
 * `+page.svelte` actually mounts the button, against a real engine answering a
 * real `/api/prices/status`. `fixtures/sample.journal` holds 14 `P` directives
 * and four live symbols, so the button's every condition is met here.
 *
 * **Never click it in this suite.** A press would make a live request to Yahoo
 * Finance — no network in CI, and a different answer every day — and would
 * append `P` lines to `fixtures/sample.journal`, which is a COMMITTED file that
 * half the golden tests in this repo compare against byte for byte. The write
 * path is covered hermetically by `prices_endpoints.rs` with a fake feed.
 */
test("holdings: the Update prices button renders on the Stocks tab", async ({page}) => {
    await page.goto("/holdings?gain=all");
    await expect(page.getByTestId("holdings-table")).toBeVisible();
    await expect(page.getByTestId("update-prices")).toBeVisible();

    // It belongs to the Stocks tab only — the Other tab prices nothing from Yahoo.
    await page.getByRole("tab", {name: "Other"}).click();
    await expect(page.getByTestId("update-prices")).toHaveCount(0);
});

test("holdings: nav link works and the problems badge still shows 6", async ({page}) => {
    await page.goto("/");
    await page.getByRole("link", {name: "Holdings"}).click();
    await expect(page).toHaveTitle("Ledgeline — Holdings");
    await expect(page.getByTestId("holdings-table")).toBeVisible();
    await expect(page.getByRole("button", {name: "6 problems"})).toBeVisible();
});
