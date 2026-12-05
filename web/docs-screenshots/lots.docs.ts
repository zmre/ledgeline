// Plan 55 (hledger 2): lot tracking, for docs/hledger-2.md, docs/holdings/lots.md
// and docs/journal/index.md. Engine: the staged copy of
// fixtures/lots-e2e/books.journal (AAPL tracked FIFO, a sale of 15 that takes
// both lots and has a $250 gain inferred; VTI untracked).
//
// Nothing here saves: the Track lots dialog and the lot line are shot open,
// then left.
import {annotate, expect, finishMotion, shot, test} from "./harness";

test.use({journal: "lots", settings: {insightsOpen: false, journalDetail: true, lotsNoticeSeen: true}});

test("lot postings in the journal", async ({page}) => {
    // Every entry, posting lines on: the sale names the two lots it took, and
    // the gain leg lot tracking inferred is italic with its badge (boxed).
    // Tall enough for all five entries: a scroll would slide the sale under
    // the sticky header and leave the box where the gain leg used to be.
    await page.setViewportSize({width: 1280, height: 1400});
    await page.goto("/?preset=all");
    await expect(page.locator("footer")).toContainText("5 transactions");
    const gain = page.getByTestId("posting-line").filter({hasText: "revenues:gain"});
    await expect(gain).toContainText("$-250.00");
    await expect(page.getByTestId("posting-line").filter({hasText: "assets:broker"}).filter({hasText: "2 lots:"})).toBeVisible();
    await page.mouse.move(2, 2);
    const drawn = await annotate(page, [{kind: "box", target: gain}]);
    const rows = page.locator("tbody tr[data-slot]");
    await shot(page, "journal", "lot-postings", {clip: [page.locator("thead").first(), rows.last(), drawn], padding: 8});
});

test("holdings lots view", async ({page}) => {
    await page.goto("/holdings?gain=all");
    await expect(page.getByTestId("holding-AAPL")).toBeVisible();
    await page.keyboard.press("Shift+L");
    const table = page.getByTestId("holdings-lots-table");
    await expect(table.getByTestId("holdings-lot")).toHaveCount(1);
    const realised = page.getByTestId("holdings-realised");
    await expect(realised).toContainText("$250.00");
    await shot(page, "holdings", "lots-view", {clip: [page.getByRole("heading", {name: "Lots", exact: true}), table, realised], padding: 10});
});

test("track lots dialog", async ({page}) => {
    await page.goto("/holdings?gain=all");
    const vti = page.getByTestId("holding-VTI");
    await expect(vti).toBeVisible();
    for (let tries = 0; tries < 4 && (await vti.getAttribute("aria-current")) !== "true"; tries += 1) await page.keyboard.press("j");
    await expect(vti).toHaveAttribute("aria-current", "true");
    // `T` is live once the engine's write probe has answered (see e2e/lots.e2e.ts).
    const dialog = page.getByTestId("track-lots-dialog");
    await expect(async () => {
        await page.keyboard.press("Shift+T");
        await expect(dialog).toBeVisible({timeout: 500});
    }).toPass({timeout: 10_000});
    await expect(dialog.getByTestId("track-lots-commodity")).toHaveValue("VTI");
    await finishMotion(page);
    await shot(page, "holdings", "track-lots", {clip: dialog.locator(".modal-box"), padding: 0});
});

test("lot line in the editor", async ({page}) => {
    // The opening balance in the editor, `L` on the card: the AAPL posting's
    // lot line, dated and labelled (not saved).
    await page.goto("/?preset=all&q=Opening%20balances");
    await expect(page.locator("tbody tr[data-txn]").first()).toContainText("Opening balances");
    await page.keyboard.press("j");
    await page.keyboard.press("Enter");
    const dialog = page.getByRole("dialog", {name: "Edit transaction"});
    const card = dialog.getByTestId("review-card");
    await expect(card).toBeFocused();
    await page.keyboard.press("Shift+L");
    const lot = page.getByTestId("review-lot");
    await expect(lot.getByLabel("Lot date for posting 1")).toBeFocused();
    await lot.getByLabel("Lot date for posting 1").fill("2024-03-01");
    await lot.getByLabel("Lot label for posting 1").fill("first");
    await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
    await page.mouse.move(2, 2);
    await finishMotion(page);
    await shot(page, "holdings", "lot-editor", {clip: card, padding: 0});
});

test.describe("lots notice", () => {
    test.use({settings: {insightsOpen: false, journalDetail: true, lotsNoticeSeen: false}});

    test("the one-time notice", async ({page}) => {
        await page.goto("/?preset=all");
        const notice = page.getByTestId("lots-notice");
        await expect(notice).toContainText("This book uses lots.");
        await shot(page, "", "lots-notice", {clip: notice, padding: 8});
    });
});
