// docs/holdings/ — the Stocks tab (and its price fetch) and the Other tab.
// The Update prices button is pointed at, never pressed: it calls Yahoo.
import type {Page} from "@playwright/test";
import {annotate, expect, shot, test} from "./harness";

const SECTION = "holdings";

/** Opens a Commodities panel and waits for its Show in list. */
const openCommodities = async (page: Page) => {
    await page.keyboard.press("c");
    const control = page.getByTestId("holdings-commodities");
    await expect(control).toHaveAttribute("open", "");
    return control;
};

// The tagged portfolio: no warnings, and every category view works from tags alone.
test.describe("portfolio", () => {
    test.use({journal: "portfolio"});

    test("stocks", async ({page}) => {
        await page.goto("/holdings");
        await expect(page.getByTestId("holdings-table")).toBeVisible();
        await shot(page, SECTION, "stocks");
    });

    test("stocks table", async ({page}) => {
        await page.setViewportSize({width: 1280, height: 1600});
        await page.goto("/holdings");
        const table = page.getByTestId("holdings-table");
        await expect(table).toBeVisible();
        await shot(page, SECTION, "stocks-table", {clip: table, padding: 8});
    });

    test("update prices button", async ({page}) => {
        await page.goto("/holdings");
        await expect(page.getByTestId("holdings-table")).toBeVisible();
        const button = page.getByRole("button", {name: "Update prices"});
        const drawn = await annotate(page, [{kind: "arrow", target: button, from: {dx: -300, dy: 0}, label: "Fetch prices"}]);
        await shot(page, SECTION, "update-prices", {clip: [button, drawn], padding: 10});
    });

    // The Performance view: the return since the chart's first point.
    test("performance", async ({page}) => {
        await page.goto("/holdings?view=perf");
        await expect(page.getByTestId("chart-view-perf")).toHaveAttribute("aria-pressed", "true");
        await expect(page.getByTestId("holdings-trend")).toBeVisible();
        // Scroll first: the annotation is drawn at viewport coordinates.
        await page.getByTestId("holdings-trend").scrollIntoViewIfNeeded();
        const drawn = await annotate(page, [{kind: "box", target: page.getByTestId("chart-view"), pad: 3}]);
        await shot(page, SECTION, "performance", {clip: [page.getByTestId("holdings-trend"), page.getByTestId("chart-view"), drawn], padding: 8});
    });

    // Two rows picked: the chart and the figures above it cover those alone.
    test("narrowed to two holdings", async ({page}) => {
        await page.goto("/holdings?hold=AAPL,VTI");
        await expect(page.getByTestId("holdings-table")).toBeVisible();
        await expect(page.getByTestId("holdings-filter-chips")).toBeVisible();
        await shot(page, SECTION, "narrowed");
    });

    // An index fund beside the portfolio. The engine would ask Yahoo for the
    // fund; the answer here is invented, like the books.
    test("benchmark", async ({page}) => {
        await page.route("**/api/holdings/benchmarks?*", async (route) => {
            const url = new URL(route.request().url());
            const series = await page.request.get(url.toString().replace("/benchmarks?", "/series?"), {headers: route.request().headers()});
            const dates = ((await series.json()) as {points: {date: string}[]}).points.map((p) => p.date);
            const returns = [0, 0.012, 0.031, 0.024, 0.047, 0.055, 0.049, 0.071, 0.063, 0.082, 0.101, 0.118, 0.127, 0.131];
            const points = dates.map((date, i) => ({date, value: null, returnPct: returns[Math.min(i, returns.length - 1)]}));
            await route.fulfill({json: {benchmarks: [{symbol: "SPY", label: "S&P 500 (SPY)", slot: 0, points, stale: false, error: null}]}});
        });
        await page.setViewportSize({width: 1280, height: 1300}); // the chart and its legend at once
        await page.goto("/holdings?view=perf");
        await expect(page.getByTestId("holdings-trend")).toBeVisible();
        await page.getByTestId("benchmark-compare").click();
        await page.getByTestId("benchmark-SPY").check();
        await expect(page.getByText("S&P 500 (SPY)")).toHaveCount(2); // the panel's row and the legend
        await page.getByTestId("benchmark-compare").click(); // the open list covers the line's end
        await page.getByTestId("holdings-trend").scrollIntoViewIfNeeded();
        await page.mouse.move(0, 0); // off the chart, whose tooltip would cover the lines
        await expect(page.getByText("Your portfolio")).toHaveCount(1); // the legend, without the tooltip's row
        await shot(page, SECTION, "benchmark", {
            clip: [page.getByTestId("holdings-trend"), page.getByTestId("chart-view"), page.getByText("S&P 500 (SPY)").last()],
            padding: 8,
        });
    });

    for (const [dimension, name] of [
        ["assetClass", "allocation-asset-class"],
        ["sector", "allocation-sector"],
    ] as const) {
        test.describe(dimension, () => {
            test.use({settings: {holdingsLookups: "off", holdingsPieDimension: dimension}});
            test(name, async ({page}) => {
                await page.goto("/holdings");
                const panel = page.getByTestId("holdings-pie-panel");
                await expect(page.getByTestId("holdings-pie-dimension")).toHaveValue(dimension);
                await expect(page.getByTestId("holdings-pie-legend")).toBeVisible();
                await shot(page, SECTION, name, {clip: panel, padding: 12});
            });
        });
    }

    // The app asks only when the engine stores the settings. These engines leave
    // that to the browser, so this test changes the answer to `storage: "files"`.
    test("lookup prompt", async ({page}) => {
        await page.route("**/api/ui-prefs", async (route) => {
            if (route.request().method() !== "GET") return route.continue();
            const response = await route.fetch();
            const body = (await response.json()) as {prefs: Record<string, unknown>};
            return route.fulfill({
                response,
                json: {...body, storage: "files", prefs: {...body.prefs, holdingsLookups: "ask", holdingsPieDimension: "sector"}},
            });
        });
        await page.goto("/holdings");
        const prompt = page.getByTestId("holdings-pie-lookup-prompt");
        await expect(prompt).toBeVisible();
        await shot(page, SECTION, "allocation-prompt", {clip: page.getByTestId("holdings-pie-panel"), padding: 12});
    });
});

// Rupee books holding a dollar stock and a euro one.
test.describe("currencies", () => {
    test.use({journal: "currencies"});

    test("as recorded, one total per currency", async ({page}) => {
        await page.setViewportSize({width: 1280, height: 1600});
        await page.goto("/holdings?gain=all");
        const table = page.getByTestId("holdings-table");
        await expect(table).toBeVisible();
        await shot(page, SECTION, "currencies-recorded", {clip: table, padding: 8});
    });

    test("shown in rupees, with the panel open", async ({page}) => {
        await page.goto("/holdings?gain=all&in=%E2%82%B9");
        await expect(page.getByTestId("holdings-table")).toBeVisible();
        await openCommodities(page);
        await shot(page, SECTION, "currencies-show-in");
    });
});

test("other holdings", async ({page}) => {
    await page.goto("/holdings");
    await page.getByRole("tab", {name: "Other"}).click();
    await expect(page.getByTestId("other-holdings-table")).toBeVisible();
    await shot(page, SECTION, "other");
});

test.describe("crypto", () => {
    test.use({journal: "crypto"});

    // Coins on the Stocks tab, every one tagged `type: crypto`, the
    // pie divided by asset class.
    test("crypto holdings", async ({page}) => {
        await page.goto("/holdings");
        await expect(page.getByTestId("holdings-table")).toBeVisible();
        await expect(page.getByTestId("shares-BTC")).toHaveText("0.0499");
        await shot(page, SECTION, "crypto");
    });
});
