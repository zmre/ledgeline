// Open sample… and the gallery (plan 57 §12, phase 9), on their own server
// (5189) whose HOME is a scratch folder, so the samples it writes stay out of
// the real cache. Keyboard only.
import {existsSync} from "node:fs";
import {join} from "node:path";
import {expect, test, type Page} from "@playwright/test";
import {SAMPLES_HOME, SAMPLES_SERVER_URL} from "../playwright.config";
import {blocksRendered, openApp} from "./helpers";

const mod = process.platform === "darwin" ? "Meta" : "Control";

async function palette(page: Page, label: string): Promise<void> {
    await page.keyboard.press(`${mod}+Shift+P`);
    await page.keyboard.type(label);
    await page.keyboard.press("Enter");
}

/** Where the server writes sample `id` (macOS cache, else XDG). */
function sampleDir(id: string): string {
    const mac = join(SAMPLES_HOME, "Library/Caches/ledgeline/reporter-samples", id);
    return process.platform === "darwin" ? mac : join(SAMPLES_HOME, ".cache/ledgeline/reporter-samples", id);
}

test("Open sample… writes the reading sample and opens its dashboard", async ({page}) => {
    await openApp(page, SAMPLES_SERVER_URL);
    await palette(page, "Open sample");
    const dialog = page.getByTestId("open-sample");
    await expect(dialog).toBeVisible();
    await expect(page.getByTestId("sample-money")).toBeFocused();
    // The list is in "Open sample…" order: money, health, habits, github, nutrition, reading.
    for (let i = 0; i < 5; i++) await page.keyboard.press("j");
    await expect(page.getByTestId("sample-reading")).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(dialog).toBeHidden();
    await expect(page.getByTestId("report-title")).toHaveText("Reading");
    await expect(page.getByTestId("folder-name")).toHaveText("reading");
    await blocksRendered(page);
    expect(existsSync(join(sampleDir("reading"), "reading.journal"))).toBe(true);
});

test("Escape closes Open sample… without writing anything", async ({page}) => {
    await openApp(page, SAMPLES_SERVER_URL);
    await palette(page, "Open sample");
    await expect(page.getByTestId("open-sample")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("open-sample")).toBeHidden();
    expect(existsSync(sampleDir("habits"))).toBe(false);
});

test("a gallery report from a sample is copied into the open folder", async ({page}) => {
    await openApp(page, SAMPLES_SERVER_URL);
    await palette(page, "Open sample");
    await page.getByTestId("sample-health").focus();
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("report-title")).toHaveText("Fitness");
    await page.keyboard.press(`${mod}+n`);
    await expect(page.getByTestId("new-report")).toBeVisible();
    // The sample already has a lifting.md: name the copy.
    await page.getByTestId("new-name").fill("my-lifting");
    await page.getByTestId("new-gallery-lifting").focus();
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("report-title")).toHaveText("Lifting");
    await expect(page.getByTestId("block-editor")).toBeVisible();
    expect(existsSync(join(sampleDir("health"), "reports/my-lifting.md"))).toBe(true);
});
