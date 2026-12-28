// Settings → Accounts over slow and failed reads of the listing.
import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {keymap} from "#ui/keys/keymap.svelte.js";
import type {AccountListing} from "#ui/accounts/types.js";
import {deferred} from "#ui/testing/deferred.js";
import {fetchAccountListing} from "#lib/track/accountsHost.js";
import {track} from "#lib/track/store.svelte.js";
import AccountsSettings from "./AccountsSettings.svelte";

vi.mock("#lib/nav.js", () => ({goTab: vi.fn()}));
vi.mock("#lib/track/accountsHost.js", () => ({accountsApi: vi.fn(() => ({})), fetchAccountListing: vi.fn()}));

type Loaded = {listing: AccountListing; journal: string | null};

const listing = (journal: string, account: string): Loaded => ({
    journal,
    listing: {
        editable: true,
        canCreateFile: false,
        createFileName: "accounts.journal",
        accounts: [],
        files: [
            {
                journalId: journal,
                label: journal,
                revision: "r1",
                writable: true,
                accounts: [{journalId: journal, index: 0, line: 1, name: account, tags: [], note: ""}],
            },
        ],
    },
});

const rows = () => screen.queryAllByTestId("accounts-row").map((r) => r.dataset.account);

beforeEach(() => {
    vi.mocked(fetchAccountListing).mockReset();
    track.today = () => "2026-12-08";
    track.changes = 0;
    track.list = {journals: ["a.journal", "b.journal"], today: "2026-12-08", autoSort: false, trackers: [], warnings: []};
});
afterEach(() => {
    keymap.reset();
    track.list = null;
    track.changes = 0;
});

describe("the Accounts settings", () => {
    it("keep the accounts on screen when a refresh fails, and offer to try again", async () => {
        vi.mocked(fetchAccountListing).mockResolvedValueOnce(listing("a.journal", "a:one"));
        render(AccountsSettings);
        await screen.findByTestId("accounts-editor");
        vi.mocked(fetchAccountListing).mockRejectedValueOnce(new Error("hledger is busy"));
        track.changes += 1;
        expect((await screen.findByTestId("refresh-failed")).textContent).toContain("hledger is busy");
        expect(rows()).toEqual(["a:one"]);
        vi.mocked(fetchAccountListing).mockResolvedValueOnce(listing("a.journal", "a:two"));
        await fireEvent.click(screen.getByText("Retry"));
        await vi.waitFor(() => expect(rows()).toEqual(["a:two"]));
        expect(screen.queryByTestId("refresh-failed")).toBeNull();
    });

    it("offer to try again when there is nothing to show", async () => {
        vi.mocked(fetchAccountListing).mockRejectedValueOnce(new Error("hledger is busy")).mockResolvedValueOnce(listing("a.journal", "a:one"));
        render(AccountsSettings);
        expect((await screen.findByRole("alert")).textContent).toContain("hledger is busy");
        await fireEvent.click(screen.getByText("Try again"));
        await vi.waitFor(() => expect(rows()).toEqual(["a:one"]));
    });

    it("stay on the journal chosen when an older listing lands after its own", async () => {
        vi.mocked(fetchAccountListing).mockResolvedValueOnce(listing("a.journal", "a:one"));
        render(AccountsSettings);
        await screen.findByTestId("accounts-editor");
        const reload = deferred<Loaded>();
        const chosen = deferred<Loaded>();
        vi.mocked(fetchAccountListing).mockReturnValueOnce(reload.promise).mockReturnValueOnce(chosen.promise);
        track.changes += 1;
        await tick();
        await fireEvent.change(screen.getByTestId("accounts-journal"), {target: {value: "b.journal"}});
        chosen.resolve(listing("b.journal", "b:one"));
        await chosen.promise;
        reload.resolve(listing("a.journal", "a:one"));
        await reload.promise;
        await tick();
        expect(rows()).toEqual(["b:one"]);
        expect((screen.getByTestId("accounts-journal") as HTMLSelectElement).value).toBe("b.journal");
    });
});
