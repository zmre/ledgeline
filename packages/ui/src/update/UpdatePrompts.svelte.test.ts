// The update dialogs as each app mounts them (plan 53 WP4): consent → Yes →
// the first check → the newer-version dialog → Skip; Escape on the consent
// saves "off"; nothing at all when the engine can't check; a dialog waits for
// another modal to close; Settings' Check now. The engine is a fake `UpdateApi`.

import {fireEvent, render, screen, waitFor} from "@testing-library/svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {UpdateChecker, type UpdatePrefs} from "./checker.svelte.js";
import type {CheckPref, UpdateApi, UpdateStatus} from "./update.js";
import UpdatePrompts from "./UpdatePrompts.svelte";
import UpdateSettings from "./UpdateSettings.svelte";

const status = (over: Partial<UpdateStatus> = {}): UpdateStatus => ({
    current: "0.4.0",
    state: "idle",
    latest: null,
    url: null,
    skipped: false,
    cargo: false,
    error: null,
    ...over,
});
const URL_050 = "https://github.com/zmre/ledgeline/releases/tag/v0.5.0";
const AVAILABLE = status({state: "available", latest: "0.5.0", url: URL_050});

class FakePrefs implements UpdatePrefs {
    checkForUpdates = $state<CheckPref>("ask");
    skipped = $state<string | null>(null);
    setCheckForUpdates(pref: "on" | "off"): Promise<void> {
        this.checkForUpdates = pref;
        return Promise.resolve();
    }
    setSkippedUpdateVersion(version: string): Promise<void> {
        this.skipped = version;
        return Promise.resolve();
    }
}

function setup(first: UpdateStatus, checks: UpdateStatus[] = [], pref: CheckPref = "ask") {
    const prefs = new FakePrefs();
    prefs.checkForUpdates = pref;
    const api: UpdateApi = {
        status: vi.fn(() => Promise.resolve(first)),
        check: vi.fn(() => Promise.resolve(checks.shift() ?? first)),
    };
    const checker = new UpdateChecker({base: () => "", prefs, appName: "Ledgeline", crate: "ledgeline", api: () => api, pollDelayMs: 10});
    return {prefs, api, checker};
}

function mount(checker: UpdateChecker, ledgerOpen = true) {
    return render(UpdatePrompts, {props: {checker, ledgerOpen, settingsPlace: "Settings → General"}});
}

const escape = () => document.dispatchEvent(new KeyboardEvent("keydown", {key: "Escape"}));

afterEach(() => {
    vi.useRealTimers();
    document.body.innerHTML = "";
});

describe("COMPONENT UpdatePrompts", () => {
    it("asks once a ledger is open; Yes saves on, checks, and shows the newer release; Skip remembers it", async () => {
        const {prefs, api, checker} = setup(status(), [AVAILABLE]);
        checker.start();
        mount(checker);

        const consent = await screen.findByTestId("update-consent");
        expect(consent.textContent).toContain("Check for newer versions on startup?");
        expect(consent.textContent).toContain("Ledgeline asks GitHub for the latest version number. Nothing about you or your books is sent.");
        expect(consent.textContent).toContain("You can change this in Settings → General.");
        // Enter says yes: focus starts there.
        expect(document.activeElement).toBe(screen.getByTestId("update-consent-yes"));

        await fireEvent.click(screen.getByTestId("update-consent-yes"));

        const dialog = await screen.findByTestId("update-available");
        expect(prefs.checkForUpdates).toBe("on");
        expect(api.check).toHaveBeenCalledWith(false);
        expect(screen.queryByTestId("update-consent")).toBeNull();
        expect(screen.getByTestId("update-available-text").textContent?.replace(/\s+/g, " ").trim()).toBe("Ledgeline 0.5.0 is available. You have 0.4.0.");
        expect(screen.getByTestId("update-available-open").getAttribute("href")).toBe(URL_050);
        expect(document.activeElement).toBe(screen.getByTestId("update-available-open"));
        expect(screen.queryByTestId("update-available-cargo")).toBeNull();
        expect(dialog).toBeTruthy();

        await fireEvent.click(screen.getByTestId("update-available-skip"));

        await waitFor(() => expect(screen.queryByTestId("update-available")).toBeNull());
        expect(prefs.skipped).toBe("0.5.0");
    });

    it("Escape on the consent is No: it saves off and checks nothing", async () => {
        const {prefs, api, checker} = setup(status());
        checker.start();
        mount(checker);
        await screen.findByTestId("update-consent");

        escape();

        await waitFor(() => expect(screen.queryByTestId("update-consent")).toBeNull());
        expect(prefs.checkForUpdates).toBe("off");
        expect(api.check).not.toHaveBeenCalled();
    });

    it("shows nothing when the engine can't check", async () => {
        const {api, checker} = setup(status({state: "unavailable"}));
        checker.start();
        mount(checker);

        await waitFor(() => expect(api.status).toHaveBeenCalled());
        expect(checker.status?.state).toBe("unavailable");
        expect(screen.queryByTestId("update-consent")).toBeNull();
        expect(screen.queryByTestId("update-available")).toBeNull();
    });

    it("does not ask before a ledger is open", async () => {
        const {checker} = setup(status());
        checker.start();
        mount(checker, false);

        await waitFor(() => expect(checker.status).not.toBeNull());
        expect(screen.queryByTestId("update-consent")).toBeNull();
    });

    it("Not now closes it for this launch; a skipped version never shows", async () => {
        const {checker} = setup(AVAILABLE, [], "on");
        checker.start();
        mount(checker);
        await screen.findByTestId("update-available");

        escape();

        await waitFor(() => expect(screen.queryByTestId("update-available")).toBeNull());
        expect(checker.dismissed).toBe(true);

        const skipped = setup({...AVAILABLE, skipped: true}, [], "on");
        skipped.checker.start();
        mount(skipped.checker);
        await waitFor(() => expect(skipped.checker.status).not.toBeNull());
        expect(screen.queryByTestId("update-available")).toBeNull();
    });

    it("adds the cargo line for a cargo install", async () => {
        const {checker} = setup({...AVAILABLE, cargo: true}, [], "on");
        checker.start();
        mount(checker);

        expect((await screen.findByTestId("update-available-cargo")).textContent).toContain("cargo install ledgeline --locked");
    });

    it("waits for another modal to close", async () => {
        const other = document.createElement("div");
        other.className = "modal modal-open";
        document.body.append(other);
        const {checker} = setup(status());
        checker.start();
        mount(checker);
        await waitFor(() => expect(checker.status).not.toBeNull());
        expect(screen.queryByTestId("update-consent")).toBeNull();

        other.remove();

        expect(await screen.findByTestId("update-consent", {}, {timeout: 2500})).toBeTruthy();
    });

    it("asks again while the startup check is under way, then stops", async () => {
        const {api, checker} = setup(status({state: "pending"}), [], "on");
        checker.start();

        await waitFor(() => expect(api.status).toHaveBeenCalledTimes(3));
        await new Promise((resolve) => setTimeout(resolve, 50));
        expect(api.status).toHaveBeenCalledTimes(3);
    });
});

describe("COMPONENT UpdateSettings", () => {
    it("shows ask as off, and the toggle saves on/off", async () => {
        const {prefs, checker} = setup(status());
        render(UpdateSettings, {props: {checker}});
        const toggle = screen.getByTestId("update-check-toggle") as HTMLInputElement;
        expect(toggle.checked).toBe(false);

        await fireEvent.click(toggle);
        expect(prefs.checkForUpdates).toBe("on");
        await fireEvent.click(toggle);
        expect(prefs.checkForUpdates).toBe("off");
    });

    it("Check now asks with manual: true and says the result inline", async () => {
        const {api, checker} = setup(status(), [status({state: "upToDate", latest: "0.4.0"}), AVAILABLE], "off");
        render(UpdateSettings, {props: {checker}});
        const result = screen.getByTestId("update-check-result");

        await fireEvent.click(screen.getByTestId("update-check-now"));
        await waitFor(() => expect(result.textContent).toContain("You're up to date (0.4.0)."));
        expect(api.check).toHaveBeenCalledWith(true);

        await fireEvent.click(screen.getByTestId("update-check-now"));
        await waitFor(() => expect(result.textContent).toContain("0.5.0 is available"));
        expect(result.querySelector("a")?.getAttribute("href")).toBe(URL_050);
        // Said inline, so no dialog on top of it.
        expect(checker.dismissed).toBe(true);
    });

    it("Check now shows a failure inline", async () => {
        const failing = new UpdateChecker({
            base: () => "",
            prefs: new FakePrefs(),
            appName: "Ledgeline",
            crate: "ledgeline",
            api: () => ({status: () => Promise.resolve(status()), check: () => Promise.reject(new Error("GitHub didn't answer."))}),
        });
        render(UpdateSettings, {props: {checker: failing}});

        await fireEvent.click(screen.getByTestId("update-check-now"));
        await waitFor(() => expect(screen.getByTestId("update-check-result").textContent).toContain("GitHub didn't answer."));
    });
});
