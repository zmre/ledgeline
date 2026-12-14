// The Settings tab: the Account List Editor's home, plus Account Aliases
// (moved here from Imports).
//
// # Why nothing here writes
//
// Same reasoning `budget.e2e.ts` gives for its own screen: the e2e engine is
// launched over `fixtures/sample.journal` with editing enabled, and that
// journal's 36 `account` declarations are what five other specs (balance
// sheet, holdings, …) assert exact numbers against. A spec that declared or
// retagged an account would leave the working tree dirty and stop being
// idempotent the second time it ran. The write path is covered instead by
// `crates/ledgeline-server/tests/account_endpoints.rs`, asserting the written
// BYTES — a stronger check than clicking Save and reading a badge. What this
// spec is for is the half that only exists in the browser: the tab is
// reachable, an existing declaration's type/tags/note show correctly, and the
// old `?tab=aliases` bookmark still works. The editor's own flows (keys,
// suggestions, bulk, rename preview) are in `accounts.e2e.ts`, which writes
// nothing either.
import {expect, test} from "@playwright/test";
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

// Every tab, opened cold from its address: none may fall through to an error
// screen ("Internal Error", the page boundary, a panel's boundary) or throw an
// uncaught exception. A panel that does throw shows its message in place of the
// panel and leaves the tab strip working; this asserts none of them does over
// the fixture. The list is written out rather than imported so a renamed tab
// fails here instead of silently dropping out of the check.
const SETTINGS_TABS = ["accounts", "aliases", "hledgerConf", "auto", "projections", "appearance", "prices", "sync", "books", "assistant", "journal", "general"];

test("settings: every tab opens without an error screen or an uncaught exception", async ({page}) => {
    const uncaught: string[] = [];
    page.on("pageerror", (error) => uncaught.push(`${error.name}: ${error.message}`));
    for (const tab of SETTINGS_TABS) {
        await page.goto(`/settings?tab=${tab}`);
        await expect(page.getByRole("tablist", {name: "Settings"})).toBeVisible();
        await expect(page.getByText("Internal Error")).toHaveCount(0);
        await expect(page.getByTestId("error-page")).toHaveCount(0);
        await expect(page.getByTestId("page-error")).toHaveCount(0);
        await expect(page.getByTestId("settings-panel-error")).toHaveCount(0);
    }
    expect(uncaught).toEqual([]);
});

test("settings: is reachable from the gear icon and lists a declared account", async ({page}) => {
    await page.goto("/");
    await page.getByRole("link", {name: "Settings"}).click();
    await expect(page).toHaveTitle("Ledgeline — Settings");

    // The shared accounts editor: a table, a row opens in place.
    await page.getByTestId("accounts-filter").fill("assets:bank:checking");
    const row = page.locator('[data-testid="accounts-row"][data-account="assets:bank:checking"]');
    await row.getByTestId("accounts-row-open").click();

    const sheet = page.getByTestId("accounts-sheet");
    await expect(sheet).toBeVisible();
    await expect(sheet).toHaveAttribute("data-account", "assets:bank:checking");
    // `fixtures/sample.journal` declares this account `; type: C`: Asset, with
    // the Cash subtype ticked.
    await expect(sheet.getByRole("radio", {name: /Asset/})).toHaveAttribute("aria-checked", "true");
    await expect(sheet.getByTestId("accounts-subtype")).toBeChecked();
});

test("settings: a bookmarked /imports?tab=aliases URL is forwarded", async ({page}) => {
    // Account Aliases used to be a tab under Imports and is under Settings now.
    await page.goto("/imports?tab=aliases");
    await expect(page).toHaveURL(/\/settings\?tab=aliases/);
    await expect(page.getByTestId("imports-aliases")).toBeVisible();

    // …and it is gone from the Imports tab strip, which is the other half of the move.
    await page.goto("/imports");
    await expect(page.getByRole("tab", {name: "Account Aliases"})).toHaveCount(0);
});

test("settings: the hledger config tab shows the file in force and its controls, read-only here", async ({page}) => {
    // Nothing is saved: a save would create fixtures/hledger.conf (the engine
    // is told to ignore the developer's ~/.hledger.conf). The write path is
    // pinned on the bytes by crates/ledgeline-server/tests/conf_endpoints.rs.
    await page.goto("/settings?tab=hledgerConf");
    await expect(page.getByRole("tab", {name: "hledger config"})).toHaveAttribute("aria-selected", "true");
    await expect(page.getByTestId("settings-hledger-conf-handle")).toBeVisible();
    await expect(page.getByTestId("settings-hledger-conf-auto")).toBeVisible();
    for (const section of ["general", "balancesheet", "incomestatement", "cashflow", "balance"]) {
        await expect(page.getByTestId(`settings-hledger-conf-depth-${section}`)).toBeVisible();
    }
    await expect(page.getByTestId("settings-hledger-conf-save")).toBeDisabled();
});

test("settings: the Automatic postings tab says whether --auto is in force, and offers a new rule", async ({page}) => {
    // Read-only, like the rest of this spec. `fixtures/sample.journal` has no
    // `=` rules and no hledger.conf, so the tab says the rules are not applied
    // and that there are none; the applied case is pinned over
    // fixtures/auto-postings by crates/ledgeline-server/tests/auto_endpoints.rs
    // and the component tests.
    await page.goto("/settings");
    await page.getByRole("tab", {name: "Automatic postings"}).click();
    await expect(page).toHaveURL(/\/settings\?tab=auto/);
    await expect(page.getByTestId("settings-auto-off")).toContainText("--auto");
    await expect(page.getByTestId("settings-auto-empty")).toBeVisible();
    // A rule can be added to the main journal. Opened and cancelled, never
    // saved: the write is pinned byte-for-byte by auto_endpoints.rs.
    await page.getByTestId("settings-auto-add").click();
    await expect(page.getByTestId("settings-auto-editor")).toBeVisible();
    await expect(page.getByLabel("Forecast transactions only for the new rule")).not.toBeChecked();
    await page.getByRole("button", {name: "Cancel"}).click();
    await expect(page.getByTestId("settings-auto-editor")).toHaveCount(0);
    // The switch lives on the hledger config tab, and the notice links there.
    await page.getByTestId("settings-auto-conf-link").click();
    await expect(page).toHaveURL(/\/settings\?tab=hledgerConf/);
    await expect(page.getByTestId("settings-hledger-conf-auto")).toBeVisible();
});

test("settings: the Projections tab offers the default scenario, and changes nothing by being opened", async ({page}) => {
    // Read-only, like the rest of this spec: no choice is made, because a
    // choice writes a scenario file's header. The write is
    // projectionDefault.e2e.ts's, against its own scratch engine.
    await page.goto("/settings?tab=projections");
    await expect(page.getByRole("tab", {name: "Projections"})).toHaveAttribute("aria-selected", "true");
    await expect(page.getByTestId("settings-projections")).toBeVisible();
    const select = page.getByTestId("settings-projections-default");
    await expect(select).toBeVisible();
    await expect(select).toHaveValue("");
    await expect(select.locator("option").first()).toHaveText("None — reopen the last scenario, or start from your journal");
});
