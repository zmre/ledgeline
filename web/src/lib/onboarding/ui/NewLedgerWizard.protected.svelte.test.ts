// The File → New wizard with a protected file as the place for the books, over a
// fake engine that holds one: its password is asked over the wizard, which keeps
// its step and the export it was given; leaving locks the file again.

import {cleanup, fireEvent, render, screen, waitFor} from "@testing-library/svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {connectFakeEngine} from "#lib/testing/fakeEngine.js";
import {PASSWORD} from "#ui/lockedBooks/fakeUnlocker.js";
import {NO_LOCKED_BOOKS} from "#ui/lockedBooks/lockedBooks.js";
import NewLedgerWizard from "./NewLedgerWizard.svelte";

const mocks = vi.hoisted(() => ({offerFile: vi.fn(() => Promise.resolve()), refreshPadlock: vi.fn(() => Promise.resolve())}));
vi.mock("#lib/imports/importStore.svelte.js", () => ({importStore: {reloadCapabilities: () => Promise.resolve(), offerFile: mocks.offerFile}}));
vi.mock("#lib/lockedBooks.js", () => ({lockedBooks: {refresh: mocks.refreshPadlock}}));

type Sent = {method: string; path: string; body: unknown; keepalive: boolean};

const LOCKED = {...NO_LOCKED_BOOKS, state: "locked", name: "My Books", hasPassword: true};
const FOLDER = {id: "f-1", name: "My Books", empty: true, protected: {name: "My Books", hasPassword: true, top: true}, problem: null};

async function engine(folder: Record<string, unknown> = {}, protectedFiles = true): Promise<Sent[]> {
    await connectFakeEngine();
    const sent: Sent[] = [];
    const json = (body: unknown) => new Response(JSON.stringify(body), {status: 200, headers: {"Content-Type": "application/json"}});
    vi.stubGlobal("fetch", (input: unknown, init?: RequestInit) => {
        const {pathname: path} = new URL(String(input));
        const method = init?.method ?? "GET";
        const body = init?.body === undefined ? undefined : (JSON.parse(String(init.body)) as Record<string, unknown>);
        sent.push({method, path, body, keepalive: init?.keepalive === true});
        const answers: Record<string, () => Response> = {
            "GET /api/new-ledger": () => json({desktop: true, journalOpen: true, protectedFiles}),
            "GET /api/new-ledger/template": () => json({accounts: []}),
            "GET /api/new-ledger/unlock": () => json(LOCKED),
            "POST /api/new-ledger/folder": () => json({folder: null, locked: LOCKED}),
            "POST /api/new-ledger/unlock": () =>
                json(
                    body?.password === PASSWORD
                        ? {result: "ok", status: NO_LOCKED_BOOKS, folder: {...FOLDER, ...folder}}
                        : {result: "wrongPassword", status: LOCKED, folder: null}
                ),
            "POST /api/new-ledger/leave": () => new Response(null, {status: 204}),
            "POST /api/new-ledger": () => json({folder: "My Books", files: ["main.journal", "accounts.journal"]}),
        };
        return Promise.resolve(answers[`${method} ${path}`]?.() ?? new Response(`no route for ${path}`, {status: 404}));
    });
    return sent;
}

const button = (id: string) => screen.getByTestId<HTMLButtonElement>(id);
const left = (sent: readonly Sent[]) => sent.filter(({path}) => path === "/api/new-ledger/leave");

async function next(arrive: string): Promise<void> {
    await waitFor(() => expect(button("new-ledger-next").disabled).toBe(false));
    await fireEvent.click(button("new-ledger-next"));
    await screen.findByTestId(arrive);
}

/** On the last step, with an export to import. */
async function toTheFolder(file: File): Promise<{onDone: ReturnType<typeof vi.fn>}> {
    const onDone = vi.fn();
    render(NewLedgerWizard, {onDone, onCancel: () => {}});
    await fireEvent.click(await screen.findByTestId("new-ledger-path-import"));
    await next("new-ledger-source");
    await fireEvent.change(screen.getByTestId("new-ledger-source"), {target: {value: "banktivity"}});
    await fireEvent.change(await screen.findByTestId("new-ledger-source-file"), {target: {files: [file]}});
    await next("new-ledger-currency");
    await fireEvent.change(screen.getByTestId("new-ledger-currency"), {target: {value: "eur"}});
    await next("new-ledger-create");
    return {onDone};
}

async function typePassword(text: string): Promise<void> {
    const field = await screen.findByTestId<HTMLInputElement>("unlock-password");
    await fireEvent.input(field, {target: {value: text}});
    await fireEvent.submit(field.form as HTMLFormElement);
}

async function chooseAndUnlock(): Promise<void> {
    await fireEvent.click(button("new-ledger-pick-folder"));
    await typePassword(PASSWORD);
    await waitFor(() => expect(screen.queryByTestId("unlock-page")).toBeNull());
}

const QIF = new File(["!Type:Bank\n"], "books.qif");

beforeEach(() => vi.clearAllMocks());
afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
});

describe("COMPONENT NewLedgerWizard — a protected file", () => {
    it("asks for the password, keeps the import that is under way, and makes the books in it", async () => {
        const sent = await engine();
        const {onDone} = await toTheFolder(QIF);
        expect(screen.getByTestId("new-ledger-place-help").textContent).toContain("choose a protected file instead");
        await fireEvent.click(button("new-ledger-pick-folder"));
        const field = await screen.findByTestId("unlock-password");
        expect(screen.getByRole("heading", {name: "My Books is locked"})).toBeDefined();
        expect(document.activeElement).toBe(field);
        await typePassword("a mistyped sentence");
        await waitFor(() => expect(screen.getByTestId("unlock-problem").textContent).toBe("That password didn't work. Check Caps Lock."));

        await typePassword(PASSWORD);
        await waitFor(() => expect(screen.getByTestId("new-ledger-folder").textContent).toContain("My Books"));
        expect(screen.queryByTestId("unlock-page")).toBeNull();
        expect(document.activeElement).toBe(screen.getByTestId("new-ledger-inside"));
        expect(screen.getByTestId<HTMLInputElement>("new-ledger-title").value).toBe("My Books");
        expect(screen.getByTestId("new-ledger-place-help").textContent).not.toContain("hoose");

        await fireEvent.click(button("new-ledger-create"));
        await waitFor(() => expect(onDone).toHaveBeenCalledWith("import"));
        const made = sent.find(({method, path}) => method === "POST" && path === "/api/new-ledger");
        expect(made?.body).toMatchObject({folderId: "f-1", title: "My Books", importing: QIF.size, currency: {commodity: "€"}});
        expect(made?.body).not.toHaveProperty("inside");
        expect(mocks.offerFile).toHaveBeenCalledExactlyOnceWith(QIF);
        // Nothing is loaded again on this path, so the padlock has to be told.
        expect(mocks.refreshPadlock).toHaveBeenCalled();
        cleanup();
        expect(left(sent)).toEqual([]);
    });

    it("goes back to the wizard from the question, and lets go of the file", async () => {
        const sent = await engine();
        await toTheFolder(QIF);
        await fireEvent.click(button("new-ledger-pick-folder"));
        await screen.findByTestId("unlock-password");
        await fireEvent.click(screen.getByRole("button", {name: "Back to the new ledger"}));
        await waitFor(() => expect(screen.queryByTestId("unlock-page")).toBeNull());
        expect(left(sent)).toHaveLength(1);
        expect(screen.queryByTestId("new-ledger-folder")).toBeNull();
        expect(button("new-ledger-create").disabled).toBe(true);
        await waitFor(() => expect(document.activeElement).toBe(button("new-ledger-pick-folder")));
    });

    it("locks it again when the wizard is left, also by a page that goes away", async () => {
        const sent = await engine();
        await toTheFolder(QIF);
        await chooseAndUnlock();
        window.dispatchEvent(new Event("pagehide"));
        expect(left(sent)).toMatchObject([{keepalive: true}]);
        cleanup();

        const again = await engine();
        await toTheFolder(QIF);
        await chooseAndUnlock();
        expect(left(again)).toEqual([]);
        cleanup();
        expect(left(again)).toHaveLength(1);
    });

    it("lets go of what is being picked when it is left meanwhile, and says nothing of it later", async () => {
        let answer: (response: Response) => void = () => {};
        const picking = new Promise<Response>((resolve) => (answer = resolve));
        const sent = await engine();
        const send = globalThis.fetch;
        vi.stubGlobal("fetch", (input: string, init?: RequestInit) => {
            const answered = send(input, init);
            return new URL(input).pathname === "/api/new-ledger/folder" ? picking : answered;
        });
        await toTheFolder(QIF);
        await fireEvent.click(button("new-ledger-pick-folder"));
        cleanup();
        expect(left(sent)).toMatchObject([{keepalive: true}]);

        render(NewLedgerWizard, {onDone: () => {}, onCancel: () => {}});
        await screen.findByTestId("new-ledger-path-import");
        answer(new Response(JSON.stringify({folder: null, locked: LOCKED}), {status: 200}));
        await new Promise((resolve) => setTimeout(resolve, 20));
        expect(screen.queryByTestId("unlock-page")).toBeNull();
    });

    it("asks for a folder when there is something in the file already", async () => {
        const sent = await engine({empty: false});
        await toTheFolder(QIF);
        await chooseAndUnlock();
        expect(screen.getByTestId("new-ledger-blocker").textContent).toContain("Name a new folder");
        await fireEvent.input(screen.getByTestId("new-ledger-inside"), {target: {value: "Shop"}});
        expect(button("new-ledger-create").disabled).toBe(false);
        await fireEvent.click(button("new-ledger-create"));
        await waitFor(() => expect(sent.find(({method, path}) => method === "POST" && path === "/api/new-ledger")?.body).toMatchObject({inside: "Shop"}));
    });

    it("says why nothing can be saved in it, and creates nothing", async () => {
        await engine({problem: "This protected file is read-only."});
        await toTheFolder(QIF);
        await chooseAndUnlock();
        expect(screen.getByTestId("new-ledger-blocker").textContent).toBe("This protected file is read-only.");
        expect(button("new-ledger-create").disabled).toBe(true);
    });

    it("offers a protected file only where one can be opened", async () => {
        await engine();
        await toTheFolder(QIF);
        expect(button("new-ledger-pick-folder").textContent).toContain("protected file");
        cleanup();
        await engine({}, false);
        await toTheFolder(QIF);
        expect(screen.getByTestId("new-ledger-wizard").textContent).not.toMatch(/protected|password/i);
    });
});
