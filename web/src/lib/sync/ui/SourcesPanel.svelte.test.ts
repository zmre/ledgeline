// Imports → Accounts, the sources half: the Sources list with its row
// actions, the Add a fetcher / Watch for files form, and the quiet "Not set
// up on this device" state for fetchers and connections.

import {fireEvent, render, screen, within} from "@testing-library/svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {fakeSyncApi, startFakeSync, type FakeSyncApi} from "#lib/testing/fakeSyncApi.js";
import {
    byDateFetcher,
    fixtureStatus,
    FIXTURE_NOW,
    invoicesFetcher,
    payoutsFetcher,
    rejectedFetcher,
    reporterElsewhere,
    revokedProblem,
    sharedFetcher,
} from "../fixtures";
import {syncStore} from "../syncStore.svelte";
import type {WireSyncStatus} from "../types";

vi.mock("$app/navigation", () => ({goto: vi.fn()}));
vi.mock("$app/paths", () => ({resolve: (path: string) => path}));

const {default: AccountsPanel} = await import("./AccountsPanel.svelte");

let stop: (() => void) | null = null;
afterEach(() => {
    stop?.();
    stop = null;
    vi.useRealTimers();
});

async function show(status: WireSyncStatus = fixtureStatus()): Promise<FakeSyncApi> {
    const api = fakeSyncApi(status);
    vi.useFakeTimers({toFake: ["Date"], now: FIXTURE_NOW * 1000});
    stop = await startFakeSync(api);
    render(AccountsPanel);
    await vi.waitFor(() => expect(syncStore.manual).not.toBeNull());
    return api;
}

const row = (id: string): HTMLElement => screen.getAllByTestId("sync-source-row").find((r) => r.dataset.id === id) as HTMLElement;

async function type(element: HTMLElement, value: string): Promise<void> {
    await fireEvent.input(element, {target: {value}});
}

describe("COMPONENT Sources", () => {
    it("lists each source with what it reads, its rules, and how it last ran", async () => {
        await show();
        const rows = within(screen.getByTestId("sync-sources")).getAllByTestId("sync-source-row");
        expect(rows.map((r) => r.dataset.id)).toEqual(["acme-invoices", "example-payouts", "apple-receipts"]);
        const acme = row("acme-invoices");
        expect(acme.textContent).toContain("imports/fetch/acme-invoices.largs");
        expect(acme.textContent).toContain("imports/rules/acme-invoices.rules → 2026.journal");
        expect(within(acme).getByTestId("sync-source-line").textContent).toMatch(/Last run 7:12\sAM · 3 new/);
        expect(within(row("apple-receipts")).getByText("Warnings from the last run")).toBeTruthy();
        expect(screen.getByTestId("sync-now")).toBeTruthy();
    });

    it("says quietly when another device is running a source or connection", async () => {
        const status = fixtureStatus();
        status.sources = status.sources.map((s) => (s.id === "acme-invoices" ? {...s, syncingElsewhere: reporterElsewhere()} : s));
        status.connections = status.connections.map((c) => ({...c, syncingElsewhere: {app: "ledgeline", since: FIXTURE_NOW - 30}}));
        await show(status);
        expect(within(row("acme-invoices")).getByTestId("sync-source-elsewhere").textContent).toBe("Syncing on another device, in Ledgeline Reporter");
        expect(within(row("acme-invoices")).queryByTestId("sync-source-problem")).toBeNull();
        expect(within(row("example-payouts")).queryByTestId("sync-source-elsewhere")).toBeNull();
        expect(screen.getByTestId("sync-connection-elsewhere").textContent).toBe("Syncing on another device");
    });

    it("runs, pauses and removes a source (asking first)", async () => {
        const api = await show();
        const acme = row("acme-invoices");
        await fireEvent.click(within(acme).getByRole("button", {name: "Run now"}));
        expect(api.runSource).toHaveBeenCalledWith("acme-invoices");
        await fireEvent.click(within(acme).getByRole("checkbox", {name: "Run Acme invoices with Sync now"}));
        expect(api.patchSource).toHaveBeenCalledWith("acme-invoices", {enabled: false});
        await fireEvent.click(within(acme).getByRole("button", {name: "Remove…"}));
        const keep = within(acme).getByRole("button", {name: "Keep it"});
        await vi.waitFor(() => expect(document.activeElement).toBe(keep));
        await fireEvent.click(within(acme).getByRole("button", {name: "Remove"}));
        expect(api.deleteSource).toHaveBeenCalledWith("acme-invoices");
    });

    it("leaves a source on when pausing it is refused", async () => {
        const api = await show();
        api.patchSource.mockRejectedValueOnce(new Error("ledgeline.toml can't be written"));
        const toggle = within(row("acme-invoices")).getByRole<HTMLInputElement>("checkbox", {name: "Run Acme invoices with Sync now"});
        await fireEvent.click(toggle);
        await vi.waitFor(() => expect(row("acme-invoices").textContent).toContain("ledgeline.toml can't be written"));
        expect(toggle.checked).toBe(true);
    });

    it("says a fetcher set up on another device quietly, with Set up here and Dismiss", async () => {
        const api = await show();
        const payouts = row("example-payouts");
        expect(within(payouts).getByTestId("sync-source-line").textContent).toBe("Not set up on this device");
        expect(within(payouts).queryByTestId("sync-source-problem")).toBeNull();
        expect(within(payouts).getByRole("button", {name: "Run now"})).toHaveProperty("disabled", true);
        const notice = within(payouts).getByTestId("sync-source-not-here");
        await fireEvent.click(within(notice).getByRole("button", {name: "Set up here…"}));
        expect(within(payouts).getByTestId("sync-source-command").textContent).toBe("ledgeline-fetcher auth add example-payouts");
        await fireEvent.click(within(notice).getByRole("button", {name: "Dismiss"}));
        expect(api.dismiss).toHaveBeenCalledWith({kind: "source", id: "example-payouts", dismissed: true});
    });

    it("keeps Set up here on the row once dismissed", async () => {
        const status = fixtureStatus();
        status.sources = [{...payoutsFetcher(), dismissed: true}];
        await show(status);
        const payouts = row("example-payouts");
        expect(within(payouts).queryByTestId("sync-source-not-here")).toBeNull();
        await fireEvent.click(within(payouts).getByRole("button", {name: "Set up here…"}));
        expect(within(payouts).getByTestId("sync-source-command")).toBeTruthy();
    });

    it("asks to allow a fetcher added on another device, naming its hosts", async () => {
        const status = fixtureStatus();
        status.sources = [sharedFetcher()];
        const api = await show(status);
        const partner = row("partner-api");
        expect(within(partner).getByTestId("sync-source-line").textContent).toBe("Not allowed on this device yet");
        expect(within(partner).queryByTestId("sync-source-problem")).toBeNull();
        expect(within(partner).getByRole("button", {name: "Run now"})).toHaveProperty("disabled", true);
        const notice = within(partner).getByTestId("sync-source-approve");
        expect(notice.textContent).toContain("Added on another device — contacts api.example.com.");
        const allow = within(notice).getByRole("button", {name: "Allow on this device"});
        expect(allow.tagName).toBe("BUTTON");
        await fireEvent.click(allow);
        expect(api.approveSource).toHaveBeenCalledWith("partner-api", "0123456789abcdef");
    });

    it("offers to have a fetcher go by id, saying why, and does it on one click", async () => {
        const status = fixtureStatus();
        status.sources = [byDateFetcher()];
        const api = await show(status);
        const acme = row("acme-invoices");
        const offer = within(acme).getByTestId("sync-source-id-offer");
        expect(offer.textContent).toContain("missed or imported twice");
        expect(offer.textContent).toContain("dedup uid %id in imports/rules/acme-invoices.rules");
        expect(offer.textContent).toContain("released hledger 2.0 can't");
        expect(within(acme).queryByTestId("sync-source-problem")).toBeNull();
        expect(api.useSourceIds).not.toHaveBeenCalled();

        const button = within(offer).getByRole("button", {name: "Go by id"});
        button.focus();
        api.status.mockResolvedValue({...status, sources: [invoicesFetcher()]});
        await fireEvent.click(button);
        expect(api.useSourceIds).toHaveBeenCalledWith("acme-invoices", "fedcba9876543210");
        const done = await within(acme).findByText("Rows are now told apart by id.");
        expect(within(acme).queryByTestId("sync-source-id-offer")).toBeNull();
        await vi.waitFor(() => expect(document.activeElement).toBe(done));
    });

    it("keeps the offer and says why when the rules changed since", async () => {
        const status = fixtureStatus();
        status.sources = [byDateFetcher()];
        const api = await show(status);
        api.useSourceIds.mockRejectedValueOnce(new Error("the rules changed after this was offered"));
        const acme = row("acme-invoices");
        await fireEvent.click(within(acme).getByRole("button", {name: "Go by id"}));
        expect((await within(acme).findByRole("alert")).textContent).toContain("the rules changed after this was offered");
        expect(within(acme).getByTestId("sync-source-id-offer")).toBeTruthy();
    });

    it("shows a rejected sign-in as a problem with the command to copy", async () => {
        const status = fixtureStatus();
        status.sources = [rejectedFetcher()];
        await show(status);
        const problem = within(row("shop-orders")).getByTestId("sync-source-problem");
        expect(problem.dataset.code).toBe("needsLogin");
        expect(within(problem).getByTestId("sync-source-command").textContent).toBe("ledgeline-fetcher auth add shop-orders");
        expect(within(problem).getByRole("button", {name: "Copy"})).toBeTruthy();
    });
});

describe("COMPONENT Source form", () => {
    it("adds a fetcher, refusing a path outside the books folder first", async () => {
        const api = await show();
        await fireEvent.click(screen.getByTestId("sync-add-fetcher"));
        const form = screen.getByTestId("sync-source-form");
        expect(within(form).getByRole("heading", {name: "Add a fetcher"})).toBeTruthy();
        await type(within(form).getByTestId("sync-source-label"), "Acme");
        await type(within(form).getByTestId("sync-source-recipe"), "/Users/someone/acme.largs");
        await type(within(form).getByTestId("sync-source-rules"), "imports/rules/acme.rules");
        await type(within(form).getByTestId("sync-source-target"), "2026.journal");
        await fireEvent.click(within(form).getByTestId("sync-source-save"));
        expect(within(form).getByText(/not a full path/)).toBeTruthy();
        expect(api.createSource).not.toHaveBeenCalled();

        await type(within(form).getByTestId("sync-source-recipe"), "imports/fetch/acme.largs");
        await fireEvent.click(within(form).getByTestId("sync-source-save"));
        expect(api.createSource).toHaveBeenCalledWith({
            kind: "fetcher",
            label: "Acme",
            recipe: "imports/fetch/acme.largs",
            rules: "imports/rules/acme.rules",
            target: "2026.journal",
            enabled: true,
        });
        await vi.waitFor(() => expect(screen.queryByTestId("sync-source-form")).toBeNull());
    });

    it("suggests recipe files from the books folder", async () => {
        const api = await show();
        await fireEvent.click(screen.getByTestId("sync-add-fetcher"));
        expect(api.sourceFiles).toHaveBeenCalledWith("largs");
        expect(api.sourceFiles).toHaveBeenCalledWith("rules");
        const recipe = within(screen.getByTestId("sync-source-form")).getByTestId("sync-source-recipe");
        await fireEvent.keyDown(recipe, {key: "ArrowDown"});
        const list = await screen.findByRole("listbox", {name: "Recipe suggestions"});
        expect(within(list).getByRole("option", {name: "imports/fetch/new-shop.largs"})).toBeTruthy();
    });

    it("watches Apple receipts and writes the bundled rules file on request", async () => {
        const api = await show();
        await fireEvent.click(screen.getByTestId("sync-watch-files"));
        const form = screen.getByTestId("sync-source-form");
        await fireEvent.click(within(form).getByRole("radio", {name: /Apple receipt emails/}));
        await type(within(form).getByTestId("sync-source-label"), "Apple");
        await type(within(form).getByTestId("sync-source-watch"), "inbox/apple/*.eml");
        await fireEvent.click(within(form).getByTestId("sync-source-apple-rules"));
        expect(api.appleRules).toHaveBeenCalledWith("apple-receipts.csv.rules");
        await vi.waitFor(() => expect((within(form).getByTestId("sync-source-rules") as HTMLInputElement).value).toBe("apple-receipts.csv.rules"));
        await type(within(form).getByTestId("sync-source-target"), "2026.journal");
        await fireEvent.click(within(form).getByTestId("sync-source-save"));
        expect(api.createSource).toHaveBeenCalledWith(
            expect.objectContaining({kind: "apple-email", watch: "inbox/apple/*.eml", rules: "apple-receipts.csv.rules"})
        );
    });

    it("edits a source with a PATCH of what changed, and Escape closes", async () => {
        const api = await show();
        await fireEvent.click(within(row("acme-invoices")).getByRole("button", {name: "Edit"}));
        const form = screen.getByTestId("sync-source-form");
        expect(within(form).getByRole("heading", {name: "Edit Acme invoices"})).toBeTruthy();
        await type(within(form).getByTestId("sync-source-rules"), "imports/rules/acme-v2.rules");
        await fireEvent.click(within(form).getByTestId("sync-source-save"));
        expect(api.patchSource).toHaveBeenCalledWith("acme-invoices", {rules: "imports/rules/acme-v2.rules"});

        await fireEvent.click(screen.getByTestId("sync-watch-files"));
        await fireEvent.keyDown(document.activeElement ?? document.body, {key: "Escape"});
        await vi.waitFor(() => expect(screen.queryByTestId("sync-source-form")).toBeNull());
    });
});

describe("COMPONENT Connection not set up on this device", () => {
    it("says so quietly, hides its problems, and offers Set up here and Dismiss", async () => {
        const status = fixtureStatus();
        status.connections = status.connections.map((c) => ({
            ...c,
            connected: false,
            state: "broken" as const,
            notOnThisDevice: true,
            problems: [revokedProblem()],
        }));
        const api = await show(status);
        const card = screen.getByTestId("sync-connection");
        expect(within(card).getAllByText("Not set up on this device").length).toBeGreaterThan(0);
        expect(within(card).queryByTestId("sync-problem")).toBeNull();
        const notice = within(card).getByTestId("sync-not-here");
        await fireEvent.click(within(notice).getByRole("button", {name: "Dismiss"}));
        expect(api.dismiss).toHaveBeenCalledWith({kind: "connection", id: status.connections[0].id, dismissed: true});
        await fireEvent.click(within(notice).getByRole("button", {name: "Set up here…"}));
        expect(screen.getByTestId("sync-wizard").dataset.step).toBe("simplefin");
    });
});
