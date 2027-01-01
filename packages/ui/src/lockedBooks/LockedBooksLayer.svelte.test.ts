// Protected books as each app mounts them, over a made-up file: a wrong and a
// right password, which journal, locking with something open or unsaved, and a
// folder that goes away under a page.

import {cleanup, fireEvent, render, screen, waitFor} from "@testing-library/svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {FakeUnlocker, PASSWORD} from "./fakeUnlocker.js";
import {LOCK_EVENT, LOCK_KEYS} from "./keys.js";
import LockButton from "./LockButton.svelte";
import LockedBooksLayer from "./LockedBooksLayer.svelte";
import {LockedBooks} from "./store.svelte.js";
import {holdUnsaved} from "./unsaved.js";

function mount(fake: FakeUnlocker, props: {onUnlockPage?: boolean; apart?: boolean} = {}) {
    const load = vi.fn<(href: string) => void>();
    const refresh = vi.fn<() => void>();
    const store = new LockedBooks({base: () => "", home: "/", unlockPage: "/unlock", refresh, api: () => fake, load, pollMs: 10});
    window.history.replaceState(null, "", props.onUnlockPage === true ? "/unlock" : "/");
    const layer = render(LockedBooksLayer, {props: {store, onUnlockPage: false, ...props}});
    render(LockButton, {props: {store}});
    return {store, load, refresh, layer};
}

const password = () => screen.findByTestId<HTMLInputElement>("unlock-password");

async function type(text: string): Promise<void> {
    const field = await password();
    await fireEvent.input(field, {target: {value: text}});
    // Enter in a field submits its form; jsdom leaves that to the browser.
    await fireEvent.submit(field.form as HTMLFormElement);
}

const release: (() => void)[] = [];
beforeEach(() => sessionStorage.clear());
afterEach(() => {
    cleanup();
    release.splice(0).forEach((one) => one());
    window.history.replaceState(null, "", "/");
});

describe("COMPONENT the unlock page", () => {
    it("asks for the password with the focus in its field, and goes to the books", async () => {
        const fake = new FakeUnlocker();
        const {load} = mount(fake, {onUnlockPage: true});
        const field = await password();
        expect(screen.getByRole("heading").textContent).toContain("Our Books is locked");
        expect(document.activeElement).toBe(field);
        await type(PASSWORD);
        await waitFor(() => expect(load).toHaveBeenCalledWith("/"));
        expect(fake.passwords).toEqual([PASSWORD]);
    });

    it("says a wrong password didn't work, and selects it", async () => {
        const {load} = mount(new FakeUnlocker(), {onUnlockPage: true});
        await type("wrong");
        await waitFor(() => expect(screen.getByTestId("unlock-problem").textContent).toBe("That password didn't work. Check Caps Lock."));
        const field = await password();
        expect(document.activeElement).toBe(field);
        expect([field.selectionStart, field.selectionEnd]).toEqual([0, 5]);
        expect(load).not.toHaveBeenCalled();
    });

    it("asks for nothing when the field is empty", async () => {
        const fake = new FakeUnlocker();
        mount(fake, {onUnlockPage: true});
        await type("");
        expect(fake.asked).not.toContain("unlock");
    });

    it("has no other keys, and Escape goes to Open other books", async () => {
        const fake = new FakeUnlocker({canOpenOther: true});
        mount(fake, {onUnlockPage: true});
        await password();
        expect(keymap.active.map((binding) => binding.layerId)).not.toContain("lock-books");
        await fireEvent.keyDown(document, {key: "Escape"});
        expect(document.activeElement).toBe(screen.getByTestId("unlock-other"));
        await fireEvent.click(screen.getByTestId("unlock-other"));
        expect(fake.asked).toContain("other");
    });

    it("explains a forgotten password when asked", async () => {
        mount(new FakeUnlocker(), {onUnlockPage: true});
        const button = await screen.findByTestId("unlock-forgot");
        expect(button.getAttribute("aria-expanded")).toBe("false");
        await fireEvent.click(button);
        expect(button.getAttribute("aria-expanded")).toBe("true");
        expect(document.getElementById(button.getAttribute("aria-controls") ?? "")?.hidden).toBe(false);
    });

    it("asks which journal is the main one, the best guess chosen", async () => {
        const fake = new FakeUnlocker();
        fake.journals = ["main.journal", "2025/old.journal"];
        const {load} = mount(fake, {onUnlockPage: true});
        await type(PASSWORD);
        const [first, second] = await screen.findAllByRole<HTMLInputElement>("radio");
        expect(first.checked).toBe(true);
        expect(document.activeElement).toBe(first);
        await fireEvent.click(second);
        await fireEvent.submit(second.form as HTMLFormElement);
        await waitFor(() => expect(load).toHaveBeenCalledWith("/"));
        expect(fake.asked).toContain("choose 1");
    });

    it("waits for a file that is downloading, then unlocks with what was typed", async () => {
        const fake = new FakeUnlocker({cloud: "iCloud", downloading: true});
        const {load} = mount(fake, {onUnlockPage: true});
        await type(PASSWORD);
        expect(screen.getByTestId("unlock-downloading").textContent).toContain("Downloading from iCloud…");
        fake.now({downloading: false});
        await waitFor(() => expect(load).toHaveBeenCalledWith("/"));
    });

    it("says when a cloud still has to catch up with a lock", async () => {
        mount(new FakeUnlocker({cloud: "iCloud", justLocked: true}), {onUnlockPage: true});
        expect((await screen.findByTestId("unlock-cloud")).textContent).toBe("Wait for iCloud to finish before opening these on another Mac.");
    });

    it("needs no password for a file without one", async () => {
        const fake = new FakeUnlocker({hasPassword: false, gone: true});
        mount(fake, {onUnlockPage: true});
        const button = await screen.findByTestId("unlock-submit");
        expect(screen.queryByTestId("unlock-password")).toBeNull();
        await fireEvent.submit((button as HTMLButtonElement).form as HTMLFormElement);
        expect(fake.passwords).toEqual([null]);
    });

    it("says what to do about files and drives it can't open", async () => {
        mount(new FakeUnlocker({state: "unsupported"}), {onUnlockPage: true});
        expect(
            await screen.findByText(/It may need a newer version of macOS\. If Finder can open it, unlock it there, then choose File > Open\./)
        ).toBeTruthy();
        cleanup();
        mount(new FakeUnlocker({state: "away"}), {onUnlockPage: true});
        await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("unlock-retry")));
        cleanup();
        const fake = new FakeUnlocker({state: "empty"});
        mount(fake, {onUnlockPage: true});
        await fireEvent.click(await screen.findByText("Show in Finder"));
        expect(fake.asked).toContain("show");
    });

    it("tries again when the drive is back", async () => {
        const fake = new FakeUnlocker({state: "away"});
        mount(fake, {onUnlockPage: true});
        const again = await screen.findByTestId<HTMLButtonElement>("unlock-retry");
        await fireEvent.submit(again.form as HTMLFormElement);
        expect(fake.passwords).toEqual([null]);
    });

    it("says another program is using the file, and tries again", async () => {
        const fake = new FakeUnlocker({state: "inUse"});
        fake.inUse = true;
        mount(fake, {onUnlockPage: true});
        const again = await screen.findByTestId<HTMLButtonElement>("unlock-retry");
        expect(screen.getByRole("heading").textContent).toContain("Our Books is in use");
        await waitFor(() => expect(document.activeElement).toBe(again));
        await fireEvent.submit(again.form as HTMLFormElement);
        await waitFor(() => expect(screen.getByTestId("unlock-problem").textContent).toContain("still using this file"));
        fake.inUse = false;
        await fireEvent.submit(again.form as HTMLFormElement);
        expect(await password()).toBeTruthy();
        expect(screen.getByTestId("unlock-problem").textContent).toBe("");
    });

    it("keeps the password that was typed when another program gets in the way", async () => {
        const fake = new FakeUnlocker();
        fake.inUse = true;
        const {load} = mount(fake, {onUnlockPage: true});
        await type(PASSWORD);
        await waitFor(() => expect(screen.getByTestId("unlock-problem").textContent).toContain("try again"));
        const field = await password();
        expect(field.value).toBe(PASSWORD);
        fake.inUse = false;
        await fireEvent.submit(field.form as HTMLFormElement);
        await waitFor(() => expect(load).toHaveBeenCalledWith("/"));
    });

    it("puts what a program said below its own words", async () => {
        const fake = new FakeUnlocker();
        fake.failure = {message: "These books couldn't be unlocked.", detail: "Details: attach failed"};
        mount(fake, {onUnlockPage: true});
        await type(PASSWORD);
        expect((await screen.findByTestId("unlock-detail")).textContent).toBe("Details: attach failed");
        expect(screen.getByTestId("unlock-problem").textContent).toBe("These books couldn't be unlocked.");
    });

    it("goes to the books when the file was unlocked elsewhere meanwhile", async () => {
        const fake = new FakeUnlocker();
        const {load} = mount(fake, {onUnlockPage: true});
        await password();
        fake.now({openElsewhere: true});
        window.dispatchEvent(new Event("focus"));
        await waitFor(() => expect(load).toHaveBeenCalledWith("/"));
        expect(fake.passwords).toEqual([null]);
    });

    it("leaves other open books alone when that happens behind them", async () => {
        const fake = new FakeUnlocker({canGoBack: true, openElsewhere: true});
        const {store} = mount(fake);
        await waitFor(() => expect(store.status).not.toBeNull());
        expect(fake.asked).not.toContain("unlock");
    });

    it("goes to the books when there is nothing to ask", async () => {
        const {load} = mount(new FakeUnlocker({state: "none"}), {onUnlockPage: true});
        await waitFor(() => expect(load).toHaveBeenCalledWith("/"));
    });

    it("goes back to the books behind the question", async () => {
        const fake = new FakeUnlocker({canGoBack: true});
        const {load} = mount(fake, {onUnlockPage: true});
        await fireEvent.click(await screen.findByTestId("unlock-back"));
        await waitFor(() => expect(load).toHaveBeenCalledWith("/"));
        expect(fake.asked).toContain("cancel");
    });
});

describe("COMPONENT an open protected file", () => {
    const open = {state: "open"} as const;

    it("goes away under a page, which is still there after unlocking", async () => {
        const fake = new FakeUnlocker(open);
        const {load, refresh} = mount(fake);
        await screen.findByTestId("lock-books");
        fake.now({state: "locked", gone: true});
        expect((await screen.findByTestId("unlock-gone")).textContent).toContain("Unlock it to go on");
        await type(PASSWORD);
        await waitFor(() => expect(screen.queryByTestId("unlock-page")).toBeNull());
        expect(refresh).toHaveBeenCalledOnce();
        expect(load).not.toHaveBeenCalled();
    });

    it("leaves a page that has nothing to do with them alone", async () => {
        const fake = new FakeUnlocker();
        const {store} = mount(fake, {apart: true});
        await waitFor(() => expect(store.status).not.toBeNull());
        expect(screen.queryByTestId("unlock-page")).toBeNull();
    });

    it("unlocks nothing by itself while such a page is up, only after it", async () => {
        const fake = new FakeUnlocker({openElsewhere: true});
        const {store, load, layer} = mount(fake, {apart: true});
        await waitFor(() => expect(store.status).not.toBeNull());
        window.dispatchEvent(new Event("focus"));
        await waitFor(() => expect(fake.asked.length).toBeGreaterThan(1));
        await new Promise((resolve) => setTimeout(resolve, 30));
        expect(fake.asked).not.toContain("unlock");
        expect(load).not.toHaveBeenCalled();
        await layer.rerender({apart: false});
        await waitFor(() => expect(load).toHaveBeenCalledWith("/"));
    });

    it("keeps a password for a file that is downloading until such a page is left", async () => {
        const fake = new FakeUnlocker({downloading: true});
        const {store, load, layer} = mount(fake);
        await type(PASSWORD);
        await waitFor(() => expect(store.waiting).toBe(true));
        await layer.rerender({apart: true});
        fake.now({downloading: false});
        const before = fake.asked.length;
        await waitFor(() => expect(fake.asked.length).toBeGreaterThan(before + 2));
        expect(fake.passwords).toEqual([PASSWORD]);
        expect(load).not.toHaveBeenCalled();
        await layer.rerender({apart: false});
        await waitFor(() => expect(load).toHaveBeenCalledWith("/"));
        expect(fake.passwords).toEqual([PASSWORD, PASSWORD]);
    });

    it("locks from the padlock and the menu, and loads the unlock page", async () => {
        const fake = new FakeUnlocker(open);
        const {load} = mount(fake);
        await screen.findByTestId("lock-books");
        window.dispatchEvent(new CustomEvent(LOCK_EVENT));
        await waitFor(() => expect(load).toHaveBeenCalledWith("/unlock"));
        expect(LOCK_EVENT).toBe("ledgeline:lock-books");
    });

    it("locks by its keys, over an open dialog too", async () => {
        const press = (): void =>
            keymap.handle(new KeyboardEvent("keydown", {key: "l", ctrlKey: true, metaKey: LOCK_KEYS.includes("meta"), altKey: LOCK_KEYS.includes("alt")}));
        const {load} = mount(new FakeUnlocker(open));
        await screen.findByTestId("lock-books");
        let dirty = true;
        release.push(holdUnsaved({what: "the invoice", dirty: () => dirty}));
        press();
        await screen.findByTestId("lock-question");
        dirty = false;
        press();
        await waitFor(() => expect(load).toHaveBeenCalledWith("/unlock"));
    });

    it("has nothing to lock without a password, or in ordinary books", async () => {
        for (const status of [{...open, hasPassword: false}, {state: "none"} as const]) {
            const fake = new FakeUnlocker(status);
            const {store} = mount(fake);
            await waitFor(() => expect(store.status).not.toBeNull());
            expect(screen.queryByTestId("lock-books")).toBeNull();
            window.dispatchEvent(new CustomEvent(LOCK_EVENT));
            expect(fake.asked).not.toContain("lock");
            cleanup();
        }
    });

    it("says what has them open, and tries again", async () => {
        const fake = new FakeUnlocker(open);
        fake.holders = [{program: "Excel", files: ["march.xlsx"]}];
        const {load} = mount(fake);
        await fireEvent.click(await screen.findByTestId("lock-books"));
        const dialog = await screen.findByTestId("lock-question");
        expect(dialog.textContent).toContain("Excel still has march.xlsx open.");
        expect(document.activeElement).toBe(screen.getByTestId("lock-again"));
        fake.holders = [];
        await fireEvent.click(screen.getByTestId("lock-again"));
        await waitFor(() => expect(load).toHaveBeenCalledWith("/unlock"));
        expect(screen.queryByTestId("lock-question")).toBeNull();
    });

    it("asks before losing something unsaved, and keeps it when told to stay", async () => {
        const fake = new FakeUnlocker(open);
        const discard = vi.fn();
        release.push(holdUnsaved({what: "the invoice", dirty: () => true, discard}));
        const {load} = mount(fake);
        await fireEvent.click(await screen.findByTestId("lock-books"));
        expect((await screen.findByTestId("lock-question")).textContent).toContain("the invoice");
        await fireEvent.click(screen.getByTestId("lock-stay"));
        expect(fake.asked).not.toContain("lock");
        await fireEvent.click(screen.getByTestId("lock-books"));
        // Something else has them open: nothing is lost yet.
        fake.holders = [{program: "Excel", files: []}];
        await fireEvent.click(await screen.findByTestId("lock-lose"));
        await screen.findByTestId("lock-again");
        expect(discard).not.toHaveBeenCalled();
        fake.holders = [];
        await fireEvent.click(screen.getByTestId("lock-again"));
        await waitFor(() => expect(load).toHaveBeenCalledWith("/unlock"));
        expect(discard).toHaveBeenCalledOnce();
    });

    it("saves first, and doesn't lock when that fails", async () => {
        const fake = new FakeUnlocker(open);
        let works = false;
        const save = vi.fn(() => Promise.resolve(works));
        release.push(holdUnsaved({what: "the invoice", dirty: () => !works, save}));
        const {load} = mount(fake);
        await fireEvent.click(await screen.findByTestId("lock-books"));
        await fireEvent.click(await screen.findByTestId("lock-save"));
        await waitFor(() => expect(screen.queryByTestId("lock-question")).toBeNull());
        expect(fake.asked).not.toContain("lock");
        await fireEvent.click(screen.getByTestId("lock-books"));
        works = true;
        await fireEvent.click(await screen.findByTestId("lock-save"));
        await waitFor(() => expect(load).toHaveBeenCalledWith("/unlock"));
    });

    it("notes a file that is nearly full or read-only, once", async () => {
        mount(new FakeUnlocker({...open, left: 8_200_000}));
        const note = await screen.findByTestId("locked-books-note");
        expect(note.textContent?.replace(/\s+/g, " ")).toContain("This protected file is nearly full: 8 MB left. How to make a bigger one");
        await fireEvent.click(screen.getByText("Dismiss"));
        expect(screen.queryByTestId("locked-books-note")).toBeNull();
        cleanup();
        const {store} = mount(new FakeUnlocker({...open, left: 8_200_000}));
        await waitFor(() => expect(store.status).not.toBeNull());
        expect(screen.queryByTestId("locked-books-note")).toBeNull();
        cleanup();
        mount(new FakeUnlocker({...open, readOnly: true}));
        expect((await screen.findByTestId("locked-books-note")).textContent).toContain("you can look but not change anything");
    });
});
