// The Settings page, mounted: Save and Discard only
// while something is unsaved, once each; ⌘/Ctrl+S; the confirmation listing
// each effect; the conflict notice after an outside edit; the read-only
// states; the accrual fold; the disabled "coming later" choices; the tabs,
// the shared Appearance panel and the time tracker's settings beside it (the
// timer button, what the running time counts, the menu bar timer: opening it,
// and whether the Invoicer opens it as it starts).
import {fireEvent, render, screen, waitFor, within} from "@testing-library/svelte";
import {tick} from "svelte";
import {beforeEach, describe, expect, it, vi} from "vitest";

const nav = vi.hoisted(() => ({url: new URL("http://localhost/app/settings"), goto: vi.fn()}));
vi.mock("$app/state", () => ({
    page: {
        get url() {
            return nav.url;
        },
        params: {},
    },
}));
vi.mock("$app/navigation", () => ({goto: nav.goto, beforeNavigate: vi.fn()}));
vi.mock("$app/paths", () => ({resolve: (path: string) => `/app${path}`}));

const api = vi.hoisted(() => ({fetch: vi.fn(), check: vi.fn(), save: vi.fn()}));
vi.mock("#lib/settingsApi.js", async (original) => ({
    ...(await original<object>()),
    fetchSettings: api.fetch,
    checkSettings: api.check,
    saveSettings: api.save,
}));

const prefsApi = vi.hoisted(() => ({
    storage: "files" as "files" | "browser",
    patch: vi.fn(),
    pin: vi.fn(),
}));
vi.mock("#lib/uiPrefs.svelte.js", async (original) => {
    const real = await original<typeof import("#lib/uiPrefs.svelte.js")>();
    // Ledgeline's tolerance comes back in the prefs; the page ignores it.
    const answer = () => ({prefs: {theme: "default", uiScale: 100, settlementToleranceBps: 300}, storage: prefsApi.storage, localKeys: []});
    const uiPrefs = new real.UiPrefs(
        {
            load: () => Promise.resolve(answer()),
            patch: (values) => {
                prefsApi.patch(values);
                return Promise.resolve(answer());
            },
            pin: (key, pinned) => {
                prefsApi.pin(key, pinned);
                return Promise.resolve({...answer(), localKeys: pinned ? [key] : []});
            },
            beacon: vi.fn(),
        },
        0
    );
    return {...real, uiPrefs};
});

// The external editor's status, as the engine would answer it.
const editorStatus = vi.hoisted(() => ({supported: false}));
vi.mock("#lib/externalEditor.svelte.js", async () => {
    const {ExternalEditor} = await import("#ui/externalEditor/store.svelte.js");
    const status = () => Promise.resolve({supported: editorStatus.supported, enabled: false, available: false, program: null, problem: null});
    return {externalEditor: new ExternalEditor({base: () => "", api: () => ({status, open: vi.fn()})})};
});

// The menu bar timer, as the engine would answer: whether it can open here,
// and what opening it does.
const timerApi = vi.hoisted(() => ({available: false, open: vi.fn()}));
vi.mock("#lib/time/track/menuBar.svelte.js", async (original) => {
    const real = await original<typeof import("#lib/time/track/menuBar.svelte.js")>();
    const {uiPrefs} = await import("#lib/uiPrefs.svelte.js");
    const api = {status: () => Promise.resolve({available: timerApi.available}), open: () => timerApi.open()};
    return {...real, menuBarTimer: new real.MenuBarTimer(api, uiPrefs, () => true)};
});

import {currentActions, resetNativeBridge} from "#ui/native/bridge.svelte.js";
import {NATIVE_CLASS} from "#ui/native/detect.js";
import {noteChange} from "#lib/changes.svelte.js";
import {EditorApiError} from "#lib/editorApi.js";
import {listenForKeys, press} from "#lib/testing/keys.js";
import {menuBarTimer} from "#lib/time/track/menuBar.svelte.js";
import {settingsPage} from "#lib/testing/settingsFixtures.js";
import {uiPrefs} from "#lib/uiPrefs.svelte.js";
import SettingsPage from "./+page.svelte";

const CLEAN = {problems: [], effects: [], refused: null};

async function mount(): Promise<void> {
    render(SettingsPage);
    await waitFor(() => expect(screen.getByTestId("settings-books")).toBeTruthy());
}

/** An element's text as it reads, its source line breaks folded away. */
const words = (element: Element | null): string => (element?.textContent ?? "").replace(/\s+/g, " ").trim();

async function edit(testid: string, value: string): Promise<void> {
    await fireEvent.input(screen.getByTestId(testid), {target: {value}});
    await tick();
}

describe("COMPONENT the Settings page", () => {
    listenForKeys();
    beforeEach(async () => {
        nav.url = new URL("http://localhost/app/settings");
        nav.goto.mockReset();
        api.fetch.mockReset().mockResolvedValue(settingsPage());
        api.check.mockReset().mockResolvedValue(CLEAN);
        api.save.mockReset().mockResolvedValue({revision: "rev-2", values: settingsPage().values, set: [], created: false});
        prefsApi.storage = "files";
        editorStatus.supported = false;
        timerApi.available = false;
        timerApi.open.mockReset().mockResolvedValue({books: "/books/main.journal"});
        menuBarTimer.available = false;
        menuBarTimer.clearError("settings");
        menuBarTimer.clearError("card");
        // Back to the defaults a test may have changed, then let that save land.
        uiPrefs.runningShows = "account";
        uiPrefs.menuBarTimer = "ask";
        await new Promise((resolve) => setTimeout(resolve, 0));
        prefsApi.patch.mockReset();
        prefsApi.pin.mockReset();
        await uiPrefs.load();
    });

    it("shows the sections in order, with labels and badges, and never a setting's name", async () => {
        await mount();
        const titles = screen.getAllByRole("heading", {level: 2}).map((h) => h.textContent?.trim());
        expect(titles).toEqual(["Company", "New invoices", "Accounts", "Payments", "Editing", "Dashboard", "Files and folders", "Books"]);
        expect(screen.getByTestId("settings-wording").textContent).toContain("Wording");
        expect(screen.getByTestId("setting-dso-days-default").textContent).toBe("Default");
        expect(screen.getByTestId("setting-default-terms-use-default")).toBeTruthy();
        expect(screen.getByTestId("setting-revenue-account-found").textContent).toBe("Found for you: revenue:consulting");
        expect(screen.getByTestId("setting-cash-deposits-affects").textContent).toBe("Affects new bookings");
        expect(screen.getByTestId("filename-example").textContent).toMatch(/^\d{4}-\d{2}-\d{2} Acme Invoice 208\.md$/);
        expect(screen.getByTestId("next-number").textContent).toContain("208");
        const text = screen.getByTestId("settings-page").textContent ?? "";
        for (const leak of ["[[", "{", "invoices-dir", "settlementLeadDays", "ledgeline.toml", "words."]) expect(text).not.toContain(leak);
    });

    it("shows Save and Discard changes once each, only while something is unsaved", async () => {
        await mount();
        expect(screen.queryByTestId("settings-save")).toBeNull();
        expect(screen.queryByTestId("settings-discard")).toBeNull();
        await edit("input-dso-days", "60");
        expect(screen.getAllByRole("button", {name: "Save"})).toHaveLength(1);
        expect(screen.getAllByRole("button", {name: "Discard changes"})).toHaveLength(1);
        expect(screen.getByTestId("settings-rail-dashboard").textContent).toContain("unsaved changes");
        await fireEvent.click(screen.getByTestId("settings-discard"));
        expect(screen.queryByTestId("settings-save")).toBeNull();
        expect((screen.getByTestId("input-dso-days") as HTMLInputElement).value).toBe("90");
    });

    it("offers Save and Discard changes in the iOS app's menu, only while something is unsaved", async () => {
        document.documentElement.classList.add(NATIVE_CLASS);
        resetNativeBridge();
        try {
            await mount();
            expect(currentActions()).toEqual([]);
            await edit("input-dso-days", "60");
            await waitFor(() => expect(currentActions().map((a) => a.id)).toEqual(["save", "discard"]));
            currentActions()[1].run();
            await tick();
            expect(currentActions()).toEqual([]);
            expect((screen.getByTestId("input-dso-days") as HTMLInputElement).value).toBe("90");
        } finally {
            document.documentElement.classList.remove(NATIVE_CLASS);
            resetNativeBridge();
        }
    });

    it("saves with ⌘/Ctrl+S, from a field too", async () => {
        await mount();
        await edit("input-dso-days", "60");
        await press("s", screen.getByTestId("input-dso-days"), {ctrlKey: true});
        await waitFor(() => expect(api.save).toHaveBeenCalled());
        expect(api.save).toHaveBeenCalledWith(expect.objectContaining({set: {"dso-days": 60}}));
        await waitFor(() => expect(screen.getByTestId("settings-saved")).toBeTruthy());
    });

    it("confirms a booking change, listing each effect in words", async () => {
        await mount();
        api.check.mockResolvedValueOnce({
            ...CLEAN,
            effects: [{key: "payment-allocation", message: "Payments you apply from now on are split pro rata."}],
        });
        await fireEvent.click(screen.getByTestId("choice-payment-allocation-pro-rata"));
        await fireEvent.click(screen.getByTestId("settings-save"));
        const dialog = await screen.findByTestId("settings-confirm");
        expect(within(dialog).getByTestId("settings-effects").textContent).toContain(
            "Splitting a payment over rows: Payments you apply from now on are split pro rata."
        );
        expect(api.save).not.toHaveBeenCalled();
        await fireEvent.click(within(dialog).getByTestId("settings-confirm-confirm"));
        await waitFor(() => expect(api.save).toHaveBeenCalledWith(expect.objectContaining({confirmed: ["payment-allocation"]})));
    });

    it("lists the waiting deposits when the change is refused", async () => {
        await mount();
        api.check.mockResolvedValueOnce({
            ...CLEAN,
            refused: {
                key: "cash-deposits",
                message: "1 deposit is waiting for its final invoice.",
                deposits: [{number: "205", customer: "Contoso", date: "2026-10-01", waiting: "$1,500.00", bookedTo: []}],
            },
        });
        await fireEvent.click(screen.getByTestId("choice-cash-deposits-liability-until-final"));
        await fireEvent.click(screen.getByTestId("settings-save"));
        const dialog = await screen.findByTestId("settings-refused");
        expect(within(dialog).getByTestId("settings-refused-deposits").textContent).toContain("Deposit invoice 205 for Contoso");
        await fireEvent.click(within(dialog).getByTestId("settings-refused-confirm"));
        expect(screen.queryByTestId("settings-save")).toBeNull();
    });

    it("asks before creating a settings file", async () => {
        api.fetch.mockResolvedValue(settingsPage({file: "missing", set: [], revision: null}));
        await mount();
        expect(screen.getByTestId("settings-no-file")).toBeTruthy();
        await edit("input-dso-days", "60");
        await fireEvent.click(screen.getByTestId("settings-save"));
        const dialog = await screen.findByTestId("settings-create-file");
        expect(dialog.textContent).toContain("These books have no settings file yet. Create it?");
        await fireEvent.click(within(dialog).getByTestId("settings-create-file-confirm"));
        await waitFor(() => expect(api.save).toHaveBeenCalledWith(expect.objectContaining({createFile: true})));
    });

    it("shows the conflict notice when the file changes under unsaved edits", async () => {
        await mount();
        await edit("input-dso-days", "60");
        api.fetch.mockResolvedValueOnce(settingsPage({revision: "rev-9"}));
        noteChange(["ledgeline.toml"]);
        const notice = await screen.findByTestId("conflict-notice");
        expect(notice.textContent).toContain("This settings file changed");
        expect((screen.getByTestId("input-dso-days") as HTMLInputElement).value).toBe("60");
        api.fetch.mockResolvedValueOnce(settingsPage({revision: "rev-9"}));
        await fireEvent.click(screen.getByTestId("conflict-reload"));
        await waitFor(() => expect(screen.queryByTestId("conflict-notice")).toBeNull());
        expect((screen.getByTestId("input-dso-days") as HTMLInputElement).value).toBe("90");
    });

    it("is read-only over a file it can't write, saying why in plain words", async () => {
        api.fetch.mockResolvedValue(
            settingsPage({
                readOnly: true,
                problem: "The invoicer settings in ledgeline.toml have a problem, so they can't be saved here.",
                problems: [{key: "filename", message: "The new invoice file name must include the invoice number."}],
            })
        );
        await mount();
        const alert = screen.getByTestId("settings-read-only");
        expect(alert.textContent).toContain("in the settings file have a problem");
        expect(alert.textContent).toContain("New invoice file name: The new invoice file name must include the invoice number.");
        expect(alert.textContent).not.toContain("ledgeline.toml");
        expect(within(alert).getByRole("button", {name: "Open the settings file"})).toBeTruthy();
        expect((screen.getByTestId("input-dso-days") as HTMLInputElement).disabled).toBe(true);
        expect(screen.queryByTestId("setting-default-terms-use-default")).toBeNull();
    });

    it("folds the cash-books choices in accrual books", async () => {
        api.fetch.mockResolvedValue(settingsPage({books: {basis: "accrual", closedThrough: null}}));
        await mount();
        expect(screen.getByTestId("settings-accrual-note").textContent).toContain("These books use accrual; the cash-books choices don't apply.");
        expect(screen.queryByTestId("setting-cash-deposits")).toBeNull();
        expect(screen.getByTestId("setting-settlementLeadDays")).toBeTruthy();
    });

    it("shows the coming-later choices disabled", async () => {
        await mount();
        for (const id of ["oldest-row-first", "keep-deferral", "first-open-day", "reverse-and-rebook"]) {
            expect((screen.getByTestId(`coming-${id}`) as HTMLInputElement).disabled, id).toBe(true);
        }
    });

    it("edits and saves a matching setting, never the tolerance; pins a matching setting", async () => {
        await mount();
        expect(screen.queryByTestId("setting-settlementToleranceBps")).toBeNull();
        expect(screen.getByTestId("settings-page").textContent).not.toMatch(/tolerance/i);
        const lookback = screen.getByTestId("input-settlementLookbackDays") as HTMLInputElement;
        expect(lookback.value).toBe("180");
        await fireEvent.change(lookback, {target: {value: "365"}});
        await fireEvent.click(screen.getByTestId("settings-save"));
        await waitFor(() => expect(prefsApi.patch).toHaveBeenCalledWith({settlementLookbackDays: 365}));
        expect(api.save).not.toHaveBeenCalled();

        await fireEvent.click(screen.getByTestId("pin-settlementLeadDays"));
        await waitFor(() => expect(prefsApi.pin).toHaveBeenCalledWith("settlementLeadDays", true));
    });

    it("chooses how unlinked payments are matched from a select, with a hint, and pins it", async () => {
        await mount();
        const select = screen.getByRole("combobox", {name: "Matching payments without a link"}) as HTMLSelectElement;
        expect(select.value).toBe("invoice-tag");
        expect([...select.options].map((o) => o.value)).toEqual(["invoice-tag", "links", "fifo"]);
        expect(screen.getByTestId("hint-receivableMatching").textContent).toContain("invoice number");
        expect(screen.getByTestId("setting-receivableMatching-default")).toBeTruthy();

        await fireEvent.change(select, {target: {value: "links"}});
        expect(screen.getByTestId("hint-receivableMatching").textContent).toContain("unapplied credit");
        expect(screen.getByTestId("setting-receivableMatching-changed")).toBeTruthy();
        await fireEvent.click(screen.getByTestId("settings-save"));
        await waitFor(() => expect(prefsApi.patch).toHaveBeenCalledWith({receivableMatching: "links"}));
        expect(api.save).not.toHaveBeenCalled();

        await fireEvent.click(screen.getByTestId("pin-receivableMatching"));
        await waitFor(() => expect(prefsApi.pin).toHaveBeenCalledWith("receivableMatching", true));
    });

    it("turns the file name's chips into the setting", async () => {
        await mount();
        await fireEvent.click(screen.getByTestId("filename-remove-customer"));
        await tick();
        expect(screen.getByTestId("filename-example").textContent).toMatch(/^\d{4}-\d{2}-\d{2} {2}Invoice 208\.md$/);
        await fireEvent.click(screen.getByTestId("settings-save"));
        await waitFor(() => expect(api.save).toHaveBeenCalledWith(expect.objectContaining({set: {filename: "{date}  Invoice {invoice_num}.md"}})));
    });

    it("moves between the tabs with the arrow keys", async () => {
        await mount();
        const books = screen.getByTestId("settings-tab-books");
        expect(books.getAttribute("aria-selected")).toBe("true");
        await fireEvent.keyDown(books, {key: "ArrowRight"});
        expect(nav.goto).toHaveBeenCalledWith("/app/settings?tab=appearance", {replace: true, reset: false});
    });

    it("shows the shared Appearance panel, with the books' pin only where it can be kept", async () => {
        nav.url = new URL("http://localhost/app/settings?tab=appearance");
        render(SettingsPage);
        expect(screen.getByTestId("appearance-shared").textContent).toContain("Shared with Ledgeline");
        expect(screen.getByTestId("appearance-pin-theme").closest("label")?.textContent).toContain("Use for these books only");
        expect(screen.queryByTestId("settings-save")).toBeNull();
    });

    it("shows the timer button's setting, on by default, saved at once to this computer's prefs and never kept for the books", async () => {
        nav.url = new URL("http://localhost/app/settings?tab=appearance");
        render(SettingsPage);
        const section = screen.getByTestId("settings-timer");
        expect(within(section).getByRole("heading", {level: 2}).textContent).toBe("Time tracker");
        const toggle = within(section).getByRole("checkbox", {name: "Show the timer button"}) as HTMLInputElement;
        expect(toggle.checked).toBe(true);
        expect(section.textContent).not.toMatch(/timerButton|ui-prefs|toml|Use for these books only/);
        await fireEvent.click(toggle);
        await waitFor(() => expect(prefsApi.patch).toHaveBeenCalledWith({timerButton: false}));
        expect(uiPrefs.timerButton).toBe(false);
        expect(prefsApi.pin).not.toHaveBeenCalled();
        expect(screen.queryByTestId("settings-save")).toBeNull();
        await fireEvent.click(toggle);
        await waitFor(() => expect(prefsApi.patch).toHaveBeenCalledWith({timerButton: true}));
    });

    it("counts the running time as chosen, that account's by default, saved at once to this computer's prefs and never kept for the books", async () => {
        nav.url = new URL("http://localhost/app/settings?tab=appearance");
        render(SettingsPage);
        const group = within(screen.getByTestId("settings-timer")).getByRole("radiogroup", {name: "The running time counts"});
        const radios = within(group).getAllByRole("radio") as HTMLInputElement[];
        expect(radios.map((radio) => words(radio.closest("label")))).toEqual([
            "That account's time today Stop or switch away, and it picks up where it left off when you come back.",
            "All of today's time",
            "This stretch only Since it last started.",
        ]);
        expect(radios.map((radio) => radio.checked)).toEqual([true, false, false]);
        expect(group.textContent).not.toMatch(/running-shows|ui-prefs|toml|Use for these books only/);
        await fireEvent.click(screen.getByTestId("settings-running-shows-day"));
        await waitFor(() => expect(prefsApi.patch).toHaveBeenCalledWith({time: {"running-shows": "day"}}));
        expect(uiPrefs.runningShows).toBe("day");
        expect(radios.map((radio) => radio.checked)).toEqual([false, true, false]);
        await fireEvent.click(screen.getByTestId("settings-running-shows-session"));
        await waitFor(() => expect(prefsApi.patch).toHaveBeenCalledWith({time: {"running-shows": "session"}}));
        expect(prefsApi.pin).not.toHaveBeenCalled();
        expect(screen.queryByTestId("settings-save")).toBeNull();
    });

    it("offers the menu bar timer only where it can open", async () => {
        nav.url = new URL("http://localhost/app/settings?tab=appearance");
        render(SettingsPage);
        // The answer has come back (not here), and still no row.
        for (let i = 0; i < 5; i++) await tick();
        expect(screen.getByTestId("settings-timer")).toBeTruthy();
        expect(screen.queryByTestId("settings-menu-bar-timer")).toBeNull();
    });

    it("opens the menu bar timer, which answers its question for good", async () => {
        timerApi.available = true;
        nav.url = new URL("http://localhost/app/settings?tab=appearance");
        render(SettingsPage);
        const row = await screen.findByTestId("settings-menu-bar-timer");
        expect(within(row).getByRole("heading", {level: 3}).textContent).toBe("Menu bar timer");
        expect(words(row)).toContain("while it runs, ⌃⌥⌘T opens it from any app. If you quit it, Open the menu bar timer brings it back.");
        expect(words(row)).toContain("Its own settings, such as its keys and starting at login, are in the menu bar timer.");
        await fireEvent.click(within(row).getByRole("button", {name: "Open the menu bar timer"}));
        await waitFor(() => expect(prefsApi.patch).toHaveBeenCalledWith({menuBarTimer: "on"}));
        expect(timerApi.open).toHaveBeenCalledOnce();
        expect(uiPrefs.menuBarTimer).toBe("on");
        expect((within(row).getByRole("checkbox", {name: "Open it when the Invoicer starts"}) as HTMLInputElement).checked).toBe(true);
        expect(within(row).queryByRole("alert")).toBeNull();
    });

    it("opening it by hand keeps an off", async () => {
        timerApi.available = true;
        uiPrefs.menuBarTimer = "off";
        nav.url = new URL("http://localhost/app/settings?tab=appearance");
        render(SettingsPage);
        const row = await screen.findByTestId("settings-menu-bar-timer");
        await fireEvent.click(within(row).getByTestId("settings-menu-bar-timer-open"));
        await waitFor(() => expect(timerApi.open).toHaveBeenCalledOnce());
        await waitFor(() => expect(menuBarTimer.busy).toBe(false));
        expect(uiPrefs.menuBarTimer).toBe("off");
        expect(prefsApi.patch).not.toHaveBeenCalledWith({menuBarTimer: "on"});
    });

    it("opens the menu bar timer as the Invoicer starts while ticked, saved at once to this computer's prefs", async () => {
        timerApi.available = true;
        nav.url = new URL("http://localhost/app/settings?tab=appearance");
        render(SettingsPage);
        const row = await screen.findByTestId("settings-menu-bar-timer");
        const box = within(row).getByRole("checkbox", {name: "Open it when the Invoicer starts"}) as HTMLInputElement;
        expect(box.classList.contains("checkbox-sm")).toBe(true);
        // Unanswered, it isn't ticked.
        expect(box.checked).toBe(false);
        await fireEvent.click(box);
        await waitFor(() => expect(prefsApi.patch).toHaveBeenCalledWith({menuBarTimer: "on"}));
        expect(uiPrefs.menuBarTimer).toBe("on");
        expect(box.checked).toBe(true);
        await fireEvent.click(box);
        await waitFor(() => expect(prefsApi.patch).toHaveBeenCalledWith({menuBarTimer: "off"}));
        expect(uiPrefs.menuBarTimer).toBe("off");
        expect(box.checked).toBe(false);
        expect(timerApi.open).not.toHaveBeenCalled();
        expect(prefsApi.pin).not.toHaveBeenCalled();
        expect(screen.queryByTestId("settings-save")).toBeNull();
    });

    it("drops the open and the start box once the engine says the Timer can't work here, saying why", async () => {
        timerApi.available = true;
        timerApi.open.mockRejectedValueOnce(
            new EditorApiError(409, "timer-unavailable", "The menu bar timer comes with the Invoicer's macOS app, and isn't available here")
        );
        nav.url = new URL("http://localhost/app/settings?tab=appearance");
        render(SettingsPage);
        const row = await screen.findByTestId("settings-menu-bar-timer");
        await fireEvent.click(within(row).getByTestId("settings-menu-bar-timer-open"));
        expect((await within(row).findByRole("alert")).textContent).toContain("isn't available here");
        expect(within(row).queryByTestId("settings-menu-bar-timer-open")).toBeNull();
        expect(within(row).queryByRole("checkbox")).toBeNull();
    });

    it("says why the menu bar timer didn't open, and leaves its question open", async () => {
        timerApi.available = true;
        timerApi.open.mockRejectedValueOnce(new EditorApiError(500, "internal", "open: no such app"));
        nav.url = new URL("http://localhost/app/settings?tab=appearance");
        render(SettingsPage);
        const row = await screen.findByTestId("settings-menu-bar-timer");
        await fireEvent.click(within(row).getByTestId("settings-menu-bar-timer-open"));
        const alert = await within(row).findByRole("alert");
        expect(alert.textContent).toContain("The menu bar timer didn't open.");
        expect(uiPrefs.menuBarTimer).toBe("ask");
        expect(prefsApi.patch).not.toHaveBeenCalledWith({menuBarTimer: "on"});
    });

    it("hides the pin in browser mode", async () => {
        prefsApi.storage = "browser";
        await uiPrefs.load();
        nav.url = new URL("http://localhost/app/settings?tab=appearance");
        render(SettingsPage);
        expect(screen.queryByTestId("appearance-pin-theme")).toBeNull();
    });

    it("shows the external editor's settings only where the engine can launch programs", async () => {
        nav.url = new URL("http://localhost/app/settings?tab=appearance");
        render(SettingsPage);
        // The status has come back (unsupported), and still no section.
        for (let i = 0; i < 5; i++) await tick();
        expect(screen.getByTestId("appearance-shared")).toBeTruthy();
        expect(screen.queryByTestId("settings-editor")).toBeNull();
    });

    it("saves the external editor's settings to the shared prefs", async () => {
        editorStatus.supported = true;
        nav.url = new URL("http://localhost/app/settings?tab=appearance");
        render(SettingsPage);
        const section = await screen.findByTestId("settings-editor");
        expect(within(section).getByRole("heading", {level: 2}).textContent).toBe("Editor");
        await fireEvent.click(within(section).getByTestId("external-editor-toggle"));
        await waitFor(() => expect(prefsApi.patch).toHaveBeenCalledWith({externalEditor: true}));
        const command = within(section).getByTestId("external-editor-command");
        await fireEvent.input(command, {target: {value: "  neovide {filename} +{linenum} "}});
        await fireEvent.blur(command);
        await waitFor(() => expect(prefsApi.patch).toHaveBeenCalledWith({externalEditorCommand: "neovide {filename} +{linenum}"}));
    });

    it("a save over a newer file shows the conflict notice", async () => {
        await mount();
        api.save.mockRejectedValueOnce(new EditorApiError(409, "changed", "The settings file changed since this page read it.", "rev-7"));
        await edit("input-dso-days", "60");
        await fireEvent.click(screen.getByTestId("settings-save"));
        expect(await screen.findByTestId("conflict-notice")).toBeTruthy();
    });
});
