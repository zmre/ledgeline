// The update check in the page: the question once a folder is open, by
// keyboard, and Settings → General's "Updates". The prefs and update routes
// are stubbed with `page.route`, so the server is never asked to check and
// nothing reaches GitHub. Over the `shell` fixture on 5188.
import {expect, test, type Page} from "@playwright/test";
import {SHELL_SERVER_URL} from "../playwright.config";
import {openApp} from "./helpers";

const RELEASE_URL = "https://github.com/zmre/ledgeline/releases/tag/v0.6.0";
const IDLE = {current: "0.5.1", state: "idle", skipped: false, cargo: false};
const AVAILABLE = {current: "0.5.1", state: "available", latest: "0.6.0", url: RELEASE_URL, skipped: false, cargo: false};

/** Stub the routes; the answer is every PATCH and check body, in order. */
async function stubEngine(page: Page, checkForUpdates: "ask" | "off"): Promise<unknown[]> {
    const writes: unknown[] = [];
    const prefs: Record<string, unknown> = {checkForUpdates, skippedUpdateVersion: null};
    await page.route(`${SHELL_SERVER_URL}/api/ui-prefs`, async (route) => {
        if (route.request().method() === "PATCH") {
            const patch = route.request().postDataJSON() as Record<string, unknown>;
            writes.push(patch);
            Object.assign(prefs, patch);
        }
        await route.fulfill({json: {prefs, storage: "files", localKeys: [], issues: []}});
    });
    await page.route(`${SHELL_SERVER_URL}/api/update`, (route) => route.fulfill({json: IDLE}));
    await page.route(`${SHELL_SERVER_URL}/api/update/check`, async (route) => {
        writes.push(route.request().postDataJSON());
        await route.fulfill({json: AVAILABLE});
    });
    return writes;
}

test("asks once a folder is open; Enter says yes, checks, and offers the newer release", async ({page}) => {
    const writes = await stubEngine(page, "ask");
    await openApp(page, SHELL_SERVER_URL);
    const consent = page.getByTestId("update-consent");
    await expect(consent).toContainText("Ledgeline Reporter asks GitHub for the latest version number.");
    await expect(consent).toContainText("You can change this in Settings → General.");
    await expect(page.getByTestId("update-consent-yes")).toBeFocused();
    await page.keyboard.press("Enter");

    await expect(page.getByTestId("update-available-text")).toHaveText(/Ledgeline Reporter\s+0\.6\.0 is available\. You have 0\.5\.1\./);
    await expect(page.getByTestId("update-available-open")).toHaveAttribute("href", RELEASE_URL);
    expect(writes).toEqual([{checkForUpdates: "on"}, {manual: false}]);
    // Escape is Not now.
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("update-available")).toBeHidden();
});

test("Settings → General turns the check on, and Check now works without it", async ({page}) => {
    const writes = await stubEngine(page, "off");
    await openApp(page, SHELL_SERVER_URL);
    await expect(page.getByTestId("update-consent")).toHaveCount(0);
    await page.keyboard.press("ControlOrMeta+,");
    const section = page.getByTestId("updates-settings-section");
    await expect(section.getByTestId("update-check-toggle")).not.toBeChecked();
    await section.getByTestId("update-check-now").click();
    await expect(section.getByTestId("update-check-result")).toContainText("0.6.0 is available");
    // Said there, so no dialog on top of it.
    await expect(page.getByTestId("update-available")).toHaveCount(0);
    await section.getByTestId("update-check-toggle").check();
    await expect.poll(() => writes).toEqual([{manual: true}, {checkForUpdates: "on"}]);
});
