// The dashboard layout editor (plan 58 E), keyboard only, on the `editor`
// fixture copy (port 5183): Layout… from the palette, two areas drawn on a
// fresh 12-column canvas, the sections swapped between them, mod+s; the
// file gets the compact template and one `area=`, and the dashboard shows
// the grid. Then a new dashboard preset opens in the editor.
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {expect, test, type Locator, type Page} from "@playwright/test";
import {EDITOR_COPY, EDITOR_SERVER_URL} from "../playwright.config";
import {blocksRendered, openApp, reportFrame} from "./helpers";

const mod = process.platform === "darwin" ? "Meta" : "Control";
const file = (path: string): string => readFileSync(join(EDITOR_COPY, path), "utf8");

test.describe.configure({mode: "serial"});

async function press(page: Page, key: string, times = 1): Promise<void> {
    for (let i = 0; i < times; i++) await page.keyboard.press(key);
}

async function openLayout(page: Page): Promise<Locator> {
    await page.keyboard.press(`${mod}+Shift+P`);
    const palette = page.getByTestId("palette");
    await expect(palette).toBeVisible();
    await page.keyboard.type("layout");
    await page.keyboard.press("Enter");
    const editor = page.getByTestId("layout-editor");
    await expect(editor).toBeVisible();
    return editor;
}

test("Layout… draws two areas by keyboard, assigns the sections and saves a compact template", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, "reports/layout.md");
    await blocksRendered(page);
    const before = file("reports/layout.md");
    await openLayout(page);

    // The file's `"a" "b" / 1fr` opens on the canvas, which has the keys.
    const canvas = page.getByTestId("layout-canvas");
    await expect(canvas).toBeFocused();
    await expect(page.getByTestId("layout-area-a")).toBeVisible();
    await expect(page.getByTestId("layout-area-b")).toBeVisible();
    // Start over: Delete both areas (the cursor starts on `a`).
    await page.keyboard.press("Delete");
    await page.keyboard.press("ArrowDown");
    await page.keyboard.press("Delete");
    await expect(page.getByTestId("layout-area-a")).toHaveCount(0);
    await expect(page.getByTestId("layout-area-b")).toHaveCount(0);

    // Twelve columns.
    const columns = page.getByTestId("layout-columns");
    await columns.focus();
    await page.keyboard.press(`${mod}+a`);
    await page.keyboard.type("12");
    await page.keyboard.press("Tab");
    await expect(page.getByTestId("layout-column-size-11")).toHaveValue("1fr");

    // Area 1: columns 1–4, both rows. It takes the first section, "Spending".
    await canvas.focus();
    await press(page, "ArrowUp");
    await press(page, "Shift+ArrowRight", 3);
    await press(page, "Shift+ArrowDown");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("layout-area-spending")).toBeVisible();
    // Area 2: columns 5–12, both rows: "Running".
    await press(page, "ArrowRight", 4);
    await press(page, "Shift+ArrowRight", 7);
    await press(page, "Shift+ArrowDown");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("layout-area-running")).toBeVisible();
    // 4 + 8 columns over one row of areas, written compactly.
    await expect(page.getByTestId("layout-output")).toContainText(`"spending running" / 1fr 2fr`);

    // Swap the sections: Spending on the wide right, Running on the left.
    await page.getByTestId("layout-section-area-0").focus();
    await page.getByTestId("layout-section-area-0").selectOption("running");
    await page.getByTestId("layout-section-area-1").focus();
    await page.getByTestId("layout-section-area-1").selectOption("spending");
    await expect(page.getByTestId("preview-section-0")).toContainText("running");
    await expect(page.getByTestId("preview-section-1")).toContainText("spending");

    await page.keyboard.press(`${mod}+s`);
    await expect(page.getByTestId("layout-editor")).toBeHidden();
    await expect(page.getByTestId("notice")).toContainText("Saved the layout");

    // The frontmatter has the compact template; only the second section is
    // named (first-appearance order already puts the first in `running`).
    const after = file("reports/layout.md");
    expect(after).toContain(`grid-template: '"spending running" / 1fr 2fr'\n`);
    expect(after.match(/\{area=/g)).toHaveLength(1);
    expect(after).toContain("\n--- {area=spending}\n\n## Running");
    // Nothing else moved.
    const blocks = (text: string) => text.match(/```ledgeline-report[\s\S]*?```/g);
    expect(blocks(after)).toEqual(blocks(before));

    // The dashboard shows the grid: Running on the left, Spending on the right.
    // The page reloads with the new frontmatter; wait for it to reflow.
    const sections = reportFrame(page).locator(".mbr-grid > section");
    await expect(async () => {
        await expect(sections).toHaveCount(2);
        const spending = await sections.nth(0).boundingBox();
        const running = await sections.nth(1).boundingBox();
        expect(spending).not.toBeNull();
        expect(running).not.toBeNull();
        if (spending !== null && running !== null) {
            expect(running.x).toBeLessThan(spending.x);
            expect(Math.abs(running.y - spending.y)).toBeLessThan(2);
            // 1fr : 2fr.
            expect(spending.width).toBeGreaterThan(running.width * 1.5);
        }
    }).toPass({timeout: 10_000});
    await blocksRendered(page);
});

test("areas are one click, move and resize by mouse or keys, and refuse overlaps", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, "reports/layout.md");
    await blocksRendered(page);
    await openLayout(page);
    const canvas = page.getByTestId("layout-canvas");
    const areas = canvas.locator(".lr-area");
    const status = page.getByTestId("layout-status");
    // Room below the file's two areas: four columns, three rows.
    for (const [axis, count] of [
        ["layout-columns", "4"],
        ["layout-rows", "3"],
    ] as const) {
        await page.getByTestId(axis).focus();
        await page.keyboard.press(`${mod}+a`);
        await page.keyboard.type(count);
        await page.keyboard.press("Tab");
    }
    await expect(areas).toHaveCount(2);
    const centre = async (row: number, column: number) => {
        const box = await page.locator(`#lr-layout-cell-${row}-${column}`).boundingBox();
        expect(box).not.toBeNull();
        return {x: box!.x + box!.width / 2, y: box!.y + box!.height / 2};
    };

    // A click on an empty cell makes a one-cell area.
    const start = await centre(2, 0);
    await page.mouse.click(start.x, start.y);
    await expect(areas).toHaveCount(3);
    await expect(canvas).toBeFocused();

    // alt+shift+→ widens it; alt+→ moves it.
    await page.keyboard.press("Alt+Shift+ArrowRight");
    await expect(status).toContainText("row 3, column 1, 1 by 2");
    await page.keyboard.press("Alt+ArrowRight");
    await expect(status).toContainText("row 3, column 2, 1 by 2");

    // Drag it by its middle two cells right…
    const from = await centre(2, 1);
    const to = await centre(2, 3);
    await page.mouse.move(from.x, from.y);
    await page.mouse.down();
    await page.mouse.move(to.x, to.y, {steps: 4});
    await page.mouse.up();
    await expect(status).toContainText("row 3, column 3, 1 by 2");

    // …and its top edge up a row.
    const handle = page.locator('[data-testid^="layout-handle-"][data-testid$="-n"]').last();
    const grip = await handle.boundingBox();
    expect(grip).not.toBeNull();
    const up = await centre(1, 2);
    await page.mouse.move(grip!.x + grip!.width / 2, grip!.y + grip!.height / 2);
    await page.mouse.down();
    await page.mouse.move(up.x, up.y, {steps: 4});
    await page.mouse.up();
    await expect(status).toContainText("row 2, column 3, 2 by 2");

    // Narrower, one column left; then up into "running": refused.
    await page.keyboard.press("Alt+Shift+ArrowLeft");
    await page.keyboard.press("Alt+ArrowLeft");
    await expect(status).toContainText("row 2, column 2, 2 by 1");
    await page.keyboard.press("Alt+ArrowUp");
    await expect(status).toContainText("overlaps");
});

test("a new dashboard preset opens in the layout editor", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, "reports/edit-me.md");
    await page.keyboard.press(`${mod}+n`);
    await expect(page.getByTestId("new-report")).toBeVisible();
    await page.keyboard.type("Laid out");
    await expect(page.getByTestId("new-preset-two-columns")).toBeVisible();
    // Document, one column, two columns.
    await press(page, "ArrowDown", 2);
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("report-title")).toHaveText("Laid out");
    const editor = page.getByTestId("layout-editor");
    await expect(editor).toBeVisible();
    await expect(page.getByTestId("layout-canvas")).toBeFocused();
    for (const area of ["a", "b", "c", "d"]) await expect(page.getByTestId(`layout-area-${area}`)).toBeVisible();
    // Nothing changed: Escape closes at once.
    await page.keyboard.press("Escape");
    await expect(editor).toBeHidden();
});

test("a wide table scrolls inside its grid area instead of overflowing the page", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, "reports/wide.md");
    await blocksRendered(page);
    const frame = reportFrame(page);
    // The page itself doesn't scroll sideways…
    await expect.poll(() => frame.locator("html").evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(1);
    // …the block's content does, and stays inside its area.
    const content = frame.locator(".lr-content").first();
    expect(await content.evaluate((el) => el.scrollWidth > el.clientWidth)).toBe(true);
    const area = await frame.locator(".mbr-grid > *").first().boundingBox();
    const block = await frame.locator(".lr-block").first().boundingBox();
    expect(area).not.toBeNull();
    expect(block).not.toBeNull();
    if (area !== null && block !== null) expect(block.x + block.width).toBeLessThanOrEqual(area.x + area.width + 1);
});

test("slides hide the block tools and ring, and shrink a block that won't fit its slide", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, "reports/slides.md");
    const frame = reportFrame(page);
    await expect(frame.locator(".reveal .lr-content").first()).toBeAttached({timeout: 15_000});
    // Both the chart and the table show.
    await expect(frame.locator(".reveal .lr-content svg")).toHaveCount(1);
    await expect(frame.locator(".reveal .lr-content table")).toHaveCount(1);
    await expect(frame.locator(".reveal .lr-toolbar").first()).toBeHidden();
    // The slide fits: the block shrank instead of running off the bottom.
    await expect
        .poll(() =>
            frame.locator("body").evaluate(() => {
                const slides = document.querySelector<HTMLElement>(".reveal .slides");
                const present = slides?.querySelector<HTMLElement>("section.present");
                const content = present?.querySelector<HTMLElement>(".lr-content");
                if (!slides || !present || !content) return null;
                return {fits: present.scrollHeight <= slides.offsetHeight + 1, zoom: content.style.zoom};
            })
        )
        .toEqual({fits: true, zoom: expect.stringMatching(/^0\./)});
    // A click selects nothing visible: no ring.
    await frame.locator(".reveal .lr-block").first().click();
    expect(
        await frame
            .locator(".reveal .lr-block")
            .first()
            .evaluate((el) => getComputedStyle(el).boxShadow)
    ).toBe("none");
});

test("a click on a heading in a dashboard doesn't fold its section", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, "reports/wide.md");
    await blocksRendered(page);
    const frame = reportFrame(page);
    const heading = frame.locator("main h2").first();
    await expect(heading).toHaveClass(/mbr-heading-enhanced/);
    await heading.click();
    await heading.press("Enter");
    await expect(frame.locator(".sectionhidden")).toHaveCount(0);
    await expect(frame.locator(".lr-block").first()).toBeVisible();
});

test("in a dashboard each chart is drawn at its own width, and blocks side by side fill the row", async ({page}) => {
    await page.setViewportSize({width: 1500, height: 900});
    await openApp(page, EDITOR_SERVER_URL, "reports/spans.md");
    await blocksRendered(page);
    const frame = reportFrame(page);
    const svgs = frame.locator(".lr-content svg");
    await expect(svgs).toHaveCount(2);
    // Drawn at their own widths: the wide one about twice the narrow one,
    // both the same height (no scaling up of a narrow drawing).
    const size = async (i: number) => ({
        w: Number(await svgs.nth(i).getAttribute("width")),
        h: Number(await svgs.nth(i).getAttribute("height")),
    });
    await expect.poll(async () => (await size(0)).w / (await size(1)).w).toBeGreaterThan(1.6);
    expect((await size(0)).h).toBe((await size(1)).h);
    const [wide, narrow] = await Promise.all([svgs.nth(0).boundingBox(), svgs.nth(1).boundingBox()]);
    expect(Math.abs(wide!.height - narrow!.height)).toBeLessThan(4);
    // The blocks fill their cells' height.
    const blocks = frame.locator(".lr-block");
    const [a, b] = await Promise.all([blocks.nth(0).boundingBox(), blocks.nth(1).boundingBox()]);
    expect(Math.abs(a!.y + a!.height - (b!.y + b!.height))).toBeLessThan(2);
});

test("a block's hover arrows move it, like alt+↑/↓", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, "reports/spans.md");
    await blocksRendered(page);
    const frame = reportFrame(page);
    const second = frame.locator(".lr-block").nth(1);
    await second.hover();
    const up = second.getByRole("button", {name: "Move up"});
    await expect(up).toBeVisible();
    await expect(up).toHaveAttribute("title", "Move up (alt+↑)");
    await up.click();
    await expect(page.getByTestId("notice")).toContainText("Moved the block up");
});

test("a cell with a heading and a short block still fills the row beside a tall one", async ({page}) => {
    await page.setViewportSize({width: 1500, height: 900});
    await openApp(page, EDITOR_SERVER_URL, "reports/heights.md");
    await blocksRendered(page);
    // Two blocks on the left; a heading and a pie on the right.
    const blocks = reportFrame(page).locator(".mbr-grid > section .lr-block");
    await expect(blocks).toHaveCount(3);
    const [a, b] = await Promise.all([blocks.nth(1).boundingBox(), blocks.nth(2).boundingBox()]);
    expect(Math.abs(a!.y + a!.height - (b!.y + b!.height))).toBeLessThan(2);
});

test("fill=yes grows a chart into the room its dashboard cell has to spare", async ({page}) => {
    await page.setViewportSize({width: 1500, height: 900});
    await openApp(page, EDITOR_SERVER_URL, "reports/fill.md");
    await blocksRendered(page);
    const frame = reportFrame(page);
    const pie = frame.locator(".lr-block").nth(2);
    const svg = pie.locator("svg");
    // Drawn taller than a pie's own 240, until the chart reaches the cell's foot.
    await expect.poll(async () => Number(await svg.getAttribute("height"))).toBeGreaterThan(300);
    await expect
        .poll(async () => {
            const [block, chart] = await Promise.all([pie.boundingBox(), svg.boundingBox()]);
            return block!.y + block!.height - (chart!.y + chart!.height);
        })
        .toBeLessThan(24);
    // Never stretched: drawn at the size it is shown.
    const box = await svg.boundingBox();
    expect(Math.abs(box!.height - Number(await svg.getAttribute("height")))).toBeLessThan(4);
});
