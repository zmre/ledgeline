// Settings → Accounts, the shared accounts editor:
// the table, the sheet that opens in place, the keyboard, the directive
// preview, bulk selection and the rename preview.
//
// # Why nothing here writes
//
// The same reason `settings.e2e.ts` gives: the engine on 5099 serves
// `fixtures/sample.journal`, whose declarations five other specs assert exact
// numbers against, so every flow here stops short of Save (an edit is
// reverted, a bulk selection cleared, a rename only previewed). "Not now" is
// left alone too: it writes the per-ledger `dismissedSuggestions` pref. The
// writes themselves are covered by `crates/ledgeline-server/tests/
// account_endpoints.rs`, asserting the bytes written.
import {expect, test, type Page} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const API_URL = "http://127.0.0.1:5099";

test.beforeEach(async ({page}) => {
    await page.addInitScript(
        ([url, token]) => {
            localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token}));
        },
        [API_URL, API_TOKEN]
    );
});

async function openAccounts(page: Page): Promise<void> {
    await page.goto("/settings");
    await expect(page.getByTestId("accounts-editor-table")).toBeVisible();
}

function row(page: Page, name: string) {
    return page.locator(`[data-testid="accounts-row"][data-account="${name}"]`);
}

test("accounts: the table lists declared and undeclared accounts with their tags, and no balances", async ({page}) => {
    await openAccounts(page);
    await expect(row(page, "assets:bank:checking")).toBeVisible();
    // A declared account with tags shows them as chips.
    await expect(row(page, "assets:property:home")).toContainText("name: Family home");
    await expect(row(page, "assets:property:home")).toContainText("bsterm: noncurrent");
    // A balance can be sixty stocks long, so it shows in the opened account only.
    await expect(page.getByTestId("accounts-editor-table").locator("thead")).not.toContainText("Balance");
});

test("accounts: a row opens in place with its summary, tabs and directive", async ({page}) => {
    await openAccounts(page);
    await row(page, "assets:property:home").getByTestId("accounts-row-open").click();
    const sheet = page.getByTestId("accounts-sheet");
    await expect(sheet.getByTestId("accounts-summary")).toContainText("Family home");
    await expect(sheet.getByTestId("accounts-summary")).toContainText("Declared in");
    await expect(sheet.getByTestId("accounts-summary")).toContainText("Balance");
    await expect(sheet.getByTestId("accounts-directive")).toContainText("bsgroup: Property");

    await sheet.getByTestId("accounts-tab-money").click();
    await expect(sheet.getByTestId("accounts-money")).toContainText("Balance sheet");
    await expect(sheet.getByTestId("accounts-money")).toContainText("Holdings");

    await sheet.getByTestId("accounts-tab-advanced").click();
    await expect(sheet.getByTestId("accounts-tag-row")).toHaveCount(5);
    // Money accounts in Ledgeline have no Tracking tab.
    await expect(sheet.getByTestId("accounts-tab-tracking")).toHaveCount(0);
});

test("accounts: the keyboard filters, moves, opens, switches tabs and closes", async ({page}) => {
    await openAccounts(page);
    await page.keyboard.press("/");
    await expect(page.getByTestId("accounts-filter")).toBeFocused();
    await page.keyboard.type("type:l");
    await page.keyboard.press("Escape");
    const rows = page.getByTestId("accounts-row");
    await expect(rows.first()).toHaveAttribute("data-account", "liabilities");
    const second = await rows.nth(1).getAttribute("data-account");
    expect(second).toMatch(/^liabilities:/);

    await page.keyboard.press("j");
    await page.keyboard.press("Enter");
    const sheet = page.getByTestId("accounts-sheet");
    await expect(sheet).toHaveAttribute("data-account", "liabilities");

    await page.keyboard.press("2");
    await expect(sheet.getByTestId("accounts-money")).toBeVisible();
    await page.keyboard.press("]");
    await expect(page.getByTestId("accounts-sheet")).toHaveAttribute("data-account", second ?? "");
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("accounts-sheet")).toHaveCount(0);
});

test("accounts: an edit shows in the directive preview and z reverts it", async ({page}) => {
    await openAccounts(page);
    await row(page, "expenses:shopping").getByTestId("accounts-row-open").click();
    const sheet = page.getByTestId("accounts-sheet");
    await expect(sheet.getByText("No changes")).toBeVisible();

    await sheet.getByPlaceholder("Shopping").fill("Shops");
    await expect(sheet.getByTestId("accounts-dirty")).toBeVisible();
    await expect(sheet.getByTestId("accounts-directive").locator("[data-diff='ins']")).toHaveText("name: Shops");

    // Leave the field (Escape), then revert from the keyboard.
    await page.keyboard.press("Escape");
    await page.keyboard.press("z");
    await expect(sheet.getByTestId("accounts-dirty")).toHaveCount(0);
    await expect(sheet.getByPlaceholder("Shopping")).toHaveValue("");
});

test("accounts: picking a type with the keyboard shows the guess dashed first", async ({page}) => {
    await openAccounts(page);
    await row(page, "expenses:shopping").getByTestId("accounts-row-open").click();
    const sheet = page.getByTestId("accounts-sheet");
    // `expenses:shopping` declares no type; `expenses` does, so it inherits.
    await expect(sheet.getByTestId("accounts-summary")).toContainText("from expenses");
    await expect(sheet.getByRole("radio", {name: /Expense/})).toHaveAttribute("aria-checked", "false");

    await sheet.getByRole("radio", {name: /Expense/}).focus();
    await page.keyboard.press("X");
    await expect(sheet.getByRole("radio", {name: /Expense/})).toHaveAttribute("aria-checked", "true");
    await expect(sheet.getByTestId("accounts-directive").locator("[data-diff='ins']")).toHaveText("type: X");
    await sheet.getByTestId("accounts-revert").click();
});

test("accounts: bulk selection shows pending tags and the change count, without saving", async ({page}) => {
    await openAccounts(page);
    await row(page, "expenses:shopping").getByTestId("accounts-row-select").check();
    await row(page, "expenses:housing:rent").getByTestId("accounts-row-select").check();
    const bar = page.getByTestId("accounts-bulkbar");
    await expect(bar).toContainText("2 selected");

    await bar.getByTestId("accounts-bulk-key").selectOption("issection");
    await bar.getByTestId("accounts-bulk-value").selectOption("opex");
    await expect(page.getByTestId("accounts-pending-chip")).toHaveCount(2);
    await expect(bar.getByTestId("accounts-bulk-summary")).toHaveText("2 lines change");

    await page.keyboard.press("Escape");
    await expect(page.getByTestId("accounts-bulkbar")).toHaveCount(0);
    await expect(page.getByTestId("accounts-pending-chip")).toHaveCount(0);
});

test("accounts: rename previews the postings and files it would change", async ({page}) => {
    await openAccounts(page);
    await row(page, "expenses:shopping").getByTestId("accounts-row-open").click();
    await page.getByTestId("accounts-rename-open").click();

    const dialog = page.getByTestId("accounts-rename");
    await dialog.getByTestId("accounts-rename-to").fill("expenses:shops");
    await dialog.getByTestId("accounts-rename-preview-button").click();
    const preview = page.getByTestId("accounts-rename-preview");
    await expect(preview).toContainText("posting");
    await expect(preview).toContainText("sample.journal");
    await expect(dialog.getByTestId("accounts-rename-apply")).toBeVisible();

    // Cancel: nothing is written.
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("accounts-rename")).toHaveCount(0);
    await expect(row(page, "expenses:shopping")).toBeVisible();
});

test("accounts: the ? sheet lists the editor's keys under Accounts", async ({page}) => {
    await openAccounts(page);
    await row(page, "assets:bank:checking").getByTestId("accounts-row-open").click();
    await page.keyboard.press("?");
    const help = page.getByRole("dialog", {name: /Keyboard shortcuts/});
    await expect(help).toContainText("Accounts");
    await expect(help).toContainText("Open the account");
    await expect(help).toContainText("Rename the account");
    await expect(help).toContainText("Select or deselect for bulk");
});
