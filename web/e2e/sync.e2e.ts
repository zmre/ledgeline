// Bank sync end to end, against the sync engine on :5093: a scratch
// copy of sample.journal (target/e2e-sync/, staged fresh per run) whose
// SimpleFIN is the fake bridge in fixtures/feeds/fake-bridge/ (see its README
// for what each account shows). Linking writes files beside the journal, which
// is why this engine has a copy of its own.
//
// CI runs the Nix release binary, which has no test fakes and ignores
// LEDGELINE_FEED_FAKE, so the spec skips there ($LEDGELINE_BIN is set).

import {existsSync, mkdirSync, readFileSync, writeFileSync} from "node:fs";
import {expect, test} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const SYNC_API = "http://127.0.0.1:5093";
const COPY = new URL("../../target/e2e-sync/", import.meta.url);
/** `https://fake.simplefin.test/claim/DEMO`, a token the fake bridge accepts. */
const FAKE_TOKEN = "aHR0cHM6Ly9mYWtlLnNpbXBsZWZpbi50ZXN0L2NsYWltL0RFTU8=";

test.skip(process.env.LEDGELINE_BIN !== undefined, "CI's release binary has no fake bridge (needs --features test-fakes)");

// One linked state carries through: connect → link → sync → disconnect.
test.describe.configure({mode: "serial"});

test.beforeEach(async ({page}) => {
    await page.addInitScript(
        ([url, token]) => localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token})),
        [SYNC_API, API_TOKEN]
    );
});

test("connects SimpleFIN, links two accounts and runs the first sync", async ({page}) => {
    await page.goto("/imports?tab=accounts");
    await page.getByTestId("sync-connect").click();
    const wizard = page.getByTestId("sync-wizard");
    await expect(wizard.getByRole("heading", {name: "How should Ledgeline get your transactions?"})).toBeVisible();
    await wizard.getByRole("button", {name: "Next"}).click();

    await wizard.getByTestId("sync-token").fill(FAKE_TOKEN);
    await expect(wizard.getByTestId("sync-token-check")).toBeVisible();
    await wizard.getByRole("button", {name: "Connect", exact: true}).click();
    await expect(wizard.getByRole("heading", {name: /SimpleFIN found 3 accounts/})).toBeVisible();

    // Lakeside and Harbor are suggested onto the journal's accounts; Summit
    // has no match yet, so it isn't synced this time.
    const summit = wizard.locator('[data-testid="sync-link-form"][data-remote="ACT-summit-savings"]');
    await summit.getByLabel("Don't sync").check();

    await wizard.getByTestId("sync-preview").click();
    await expect(wizard.getByTestId("sync-preview-row")).toHaveCount(2);
    await wizard.getByTestId("sync-finish").click();
    await expect(wizard.getByRole("heading", {name: "Linked"})).toBeVisible();
    await expect(wizard.getByTestId("sync-done-summary")).toContainText("6");
    await wizard.getByRole("button", {name: "Done"}).click();

    await expect(page.getByTestId("sync-linked-row")).toHaveCount(2);

    // What landed beside the journal: ids on every synced row, Trader Joe's
    // transacted date as hledger's secondary date, and the links (never a
    // credential) in ledgeline.toml.
    const journal = readFileSync(new URL("sample.journal", COPY), "utf8");
    expect(journal).toContain("2026-07-06 Acme Corp  ; id:");
    expect(journal).toContain("2026-07-10=2026-07-09 Trader Joe's");
    expect(journal).not.toContain("SAFEWAY"); // held: it matches the journal's 07-03 Safeway
    const toml = readFileSync(new URL("ledgeline.toml", COPY), "utf8");
    expect(toml).toContain('remoteId = "ACT-lakeside-checking"');
    expect(toml).not.toMatch(/https?:\/\//);
});

test("Sync now adds nothing new the second time", async ({page}) => {
    await page.goto("/imports?tab=accounts");
    await expect(page.getByTestId("sync-linked-row")).toHaveCount(2);
    const before = readFileSync(new URL("sample.journal", COPY), "utf8");
    await page.getByTestId("sync-now").first().click();
    await expect(page.getByTestId("sync-toast")).toBeVisible();
    await expect(page.getByTestId("sync-toast")).not.toContainText("failed");
    expect(readFileSync(new URL("sample.journal", COPY), "utf8")).toBe(before);
});

test("disconnecting keeps the links, and Connect… reattaches the same connection", async ({page}) => {
    await page.goto("/settings?tab=sync");
    const row = page.getByTestId("sync-settings-connection");
    await row.getByRole("button", {name: "Disconnect…"}).click();
    await row.getByTestId("sync-disconnect").getByRole("button", {name: "Disconnect", exact: true}).click();

    // ledgeline.toml is shared with other computers: the links stay.
    const toml = readFileSync(new URL("ledgeline.toml", COPY), "utf8");
    expect(toml).toContain("[[sync.connection]]");
    expect(toml).toContain('remoteId = "ACT-harbor-visa"');

    await page.goto("/imports?tab=accounts");
    // Without its key here the connection is quietly "not set up on this
    // device" (someone else may sync it), not a problem to fix.
    const notHere = page.getByTestId("sync-not-here");
    await expect(notHere).toBeVisible();
    await expect(page.locator('[data-testid="sync-problem"][data-code="not-connected"]')).toHaveCount(0);
    await notHere.getByRole("button", {name: "Set up here…"}).click();
    const wizard = page.getByTestId("sync-wizard");
    await expect(wizard.getByRole("heading", {name: "Paste a new setup token"})).toBeVisible();
    await wizard.getByTestId("sync-token").fill(FAKE_TOKEN);
    await wizard.getByRole("button", {name: "Connect", exact: true}).click();
    await expect(page.getByTestId("sync-not-here")).toHaveCount(0);
    await expect(page.getByTestId("sync-linked-row")).toHaveCount(2);
});

// Sources: files an outside process drops into the books folder, and fetcher
// recipes. Both live in [[sync.source]] beside the bank links.

const CARD_RULES = `skip 1
fields id, date, description, amount
dedup uid %id
date-format %Y-%m-%d
account1 assets:bank:checking
account2 expenses:unknown
currency $
`;

test("Watch for files imports a dropped CSV once, however the next download is named", async ({page}) => {
    mkdirSync(new URL("downloads/card/", COPY), {recursive: true});
    mkdirSync(new URL("imports/rules/", COPY), {recursive: true});
    writeFileSync(new URL("imports/rules/card.csv.rules", COPY), CARD_RULES);
    writeFileSync(new URL("downloads/card/card-2026-07-20.csv", COPY), "id,date,description,amount\nW1,2026-07-18,Watched Bakery,-4.50\n");

    await page.goto("/imports?tab=accounts");
    await page.getByTestId("sync-watch-files").click();
    const form = page.getByTestId("sync-source-form");
    await expect(form.getByRole("heading", {name: "Watch for files"})).toBeVisible();
    await form.getByTestId("sync-source-label").fill("Card downloads");
    await form.getByRole("combobox", {name: "Folder or pattern"}).fill("downloads/card/*.csv");
    await form.getByRole("combobox", {name: "Rules file"}).fill("imports/rules/card.csv.rules");
    await form.getByTestId("sync-source-save").click();

    const row = page.getByTestId("sync-source-row").filter({hasText: "Card downloads"});
    await expect(row).toBeVisible();
    expect(readFileSync(new URL("ledgeline.toml", COPY), "utf8")).toContain('watch = "downloads/card/*.csv"');

    await row.getByRole("button", {name: "Run now"}).click();
    await expect.poll(() => readFileSync(new URL("sample.journal", COPY), "utf8")).toContain("Watched Bakery");

    // A second download with a new name repeats W1: hledger's dedup state is
    // kept per source, so only W2 is new. The first file is left in place.
    writeFileSync(
        new URL("downloads/card/card-2026-07-27.csv", COPY),
        "id,date,description,amount\nW1,2026-07-18,Watched Bakery,-4.50\nW2,2026-07-25,Watched Florist,-12.00\n"
    );
    await row.getByRole("button", {name: "Run now"}).click();
    await expect.poll(() => readFileSync(new URL("sample.journal", COPY), "utf8")).toContain("Watched Florist");
    const journal = readFileSync(new URL("sample.journal", COPY), "utf8");
    expect(journal.split("Watched Bakery").length - 1).toBe(1);
    expect(existsSync(new URL("downloads/card/card-2026-07-20.csv", COPY))).toBe(true);
});

test("a fetcher whose login is on another device says so quietly, and Dismiss hides it", async ({page}) => {
    mkdirSync(new URL("imports/fetch/", COPY), {recursive: true});
    writeFileSync(
        new URL("imports/fetch/elsewhere.largs", COPY),
        "--url=http://127.0.0.1:9/list\n--auth=ledgeline-e2e-not-on-this-device\n--records=items\n--date=date\n--columns=date,id,amount,description\n"
    );
    writeFileSync(new URL("imports/fetch/elsewhere.rules", COPY), CARD_RULES);

    await page.goto("/imports?tab=accounts");
    await page.getByTestId("sync-add-fetcher").click();
    const form = page.getByTestId("sync-source-form");
    await form.getByTestId("sync-source-label").fill("Elsewhere API");
    await form.getByRole("combobox", {name: "Recipe"}).fill("imports/fetch/elsewhere.largs");
    await form.getByRole("combobox", {name: "Rules file"}).fill("imports/fetch/elsewhere.rules");
    await form.getByTestId("sync-source-save").click();

    const row = page.getByTestId("sync-source-row").filter({hasText: "Elsewhere API"});
    const notice = row.getByTestId("sync-source-not-here");
    await expect(notice).toBeVisible();
    await expect(row.getByTestId("sync-source-problem")).toHaveCount(0);
    await notice.getByRole("button", {name: "Dismiss"}).click();
    await expect(row.getByTestId("sync-source-not-here")).toHaveCount(0);
    await expect(row.getByRole("button", {name: "Set up here…"})).toBeVisible();

    // Dismissal is this computer's: nothing about it goes in ledgeline.toml.
    expect(readFileSync(new URL("ledgeline.toml", COPY), "utf8")).not.toContain("ismiss");
});

test("a fetcher another device added waits for Allow on this device", async ({page}) => {
    mkdirSync(new URL("imports/fetch/", COPY), {recursive: true});
    // No login: only this computer's approval stands between it and the network.
    writeFileSync(
        new URL("imports/fetch/partner.largs", COPY),
        "--url=http://127.0.0.1:9/list\n--records=items\n--date=date\n--columns=date,id,amount,description\n"
    );
    writeFileSync(new URL("imports/fetch/partner.rules", COPY), CARD_RULES);
    // As a `git pull` would bring it: straight into the shared file.
    const tomlUrl = new URL("ledgeline.toml", COPY);
    const before = existsSync(tomlUrl) ? readFileSync(tomlUrl, "utf8") : "";
    writeFileSync(
        tomlUrl,
        `${before}\n[[sync.source]]\nid = "partner-api"\nkind = "fetcher"\nlabel = "Partner API"\n` +
            `recipe = "imports/fetch/partner.largs"\nrules = "imports/fetch/partner.rules"\ntarget = "sample.journal"\n`
    );

    await page.goto("/imports?tab=accounts");
    const row = page.getByTestId("sync-source-row").filter({hasText: "Partner API"});
    const notice = row.getByTestId("sync-source-approve");
    await expect(notice).toContainText("Added on another device — contacts 127.0.0.1:9.");
    await expect(row.getByTestId("sync-source-line")).toHaveText("Not allowed on this device yet");
    await expect(row.getByTestId("sync-source-problem")).toHaveCount(0);
    await expect(row.getByRole("button", {name: "Run now"})).toBeDisabled();

    // Keyboard: the button is a plain one in tab order.
    const allow = notice.getByRole("button", {name: "Allow on this device"});
    await allow.focus();
    await page.keyboard.press("Enter");
    await expect(row.getByTestId("sync-source-approve")).toHaveCount(0);
    await expect(row.getByRole("button", {name: "Run now"})).toBeEnabled();

    // The approval is this computer's: nothing about it goes in ledgeline.toml.
    expect(readFileSync(tomlUrl, "utf8")).not.toContain("pprov");
});
