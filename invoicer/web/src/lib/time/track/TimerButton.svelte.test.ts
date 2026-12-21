// The round timer button over a fake API: a stopwatch named "Time tracker"
// that opens the tracker's panel above itself (Escape, `T` or a click
// outside closes it, focus back on the button); running, the success colour
// and a dot, and "running" in its name; before setup, the panel's setup
// link; New → Start timer…'s request opens the account search. With the
// lamp beside it on one `TrackerPanel`, only one panel is ever open.
import {fireEvent, render, screen, within} from "@testing-library/svelte";
import {describe, expect, it, vi} from "vitest";
import {listenForKeys, press} from "#lib/testing/keys.js";
import type {TrackState} from "#lib/time/types.js";
import {fakeApi, running, trackState} from "./fixtures.js";
import TimeLamp from "./TimeLamp.svelte";
import TimerButton from "./TimerButton.svelte";
import {TrackerPanel} from "./panel.svelte.js";
import {Tracker} from "./tracker.svelte.js";

async function mount(state: TrackState | null = trackState(), options: {lamp?: boolean} = {}) {
    const api = fakeApi(() => state ?? trackState());
    const tracker = new Tracker(api, () => 1_000_000);
    if (state !== null) await tracker.refresh();
    const panel = new TrackerPanel();
    if (options.lamp === true) render(TimeLamp, {tracker, trackHref: "/app/time/track", mac: true, panel});
    render(TimerButton, {tracker, trackHref: "/app/time/track", panel});
    return {api, tracker, panel};
}

const button = (): HTMLElement => screen.getByTestId("timer-button");
const lampButton = (): HTMLElement => within(screen.getByTestId("time-lamp")).getAllByRole("button")[0];
const panels = (): HTMLElement[] => screen.queryAllByTestId("time-lamp-panel");

async function settle(): Promise<void> {
    await new Promise((done) => setTimeout(done, 0));
}

/** A click as a pointer makes one: pointerdown (which outside-click dismissal sees), then the click. */
async function clickLikeAPointer(target: HTMLElement): Promise<void> {
    await fireEvent.pointerDown(target);
    await fireEvent.click(target);
}

describe("COMPONENT the timer button", () => {
    listenForKeys();

    it("shows nothing while the state is unknown", async () => {
        await mount(null);
        expect(screen.queryByTestId("timer-button")).toBeNull();
    });

    it("is a stopwatch named Time tracker, with no key in its tooltip; a click opens the panel above it", async () => {
        await mount();
        const b = button();
        expect(b.getAttribute("aria-label")).toBe("Time tracker");
        expect(b.getAttribute("title")).toBe("Time tracker");
        expect(b.getAttribute("aria-haspopup")).toBe("dialog");
        expect(b.getAttribute("aria-expanded")).toBe("false");
        expect(b.querySelector("svg[data-icon=stopwatch]")).not.toBeNull();
        expect(b.textContent?.trim()).toBe("");
        expect(b.className).toContain("btn-circle");
        expect(b.className).toContain("ll-timer-button");
        expect(screen.getByTestId("timer-button-host").className).toContain("print:hidden");
        expect(screen.queryByTestId("timer-button-dot")).toBeNull();

        await fireEvent.click(b);
        const dialog = screen.getByRole("dialog", {name: "Time tracker"});
        expect(dialog.dataset.placement).toBe("button");
        expect(dialog.className).toContain("ll-timer-panel");
        expect(dialog.id).toBe(b.getAttribute("aria-controls"));
        expect(b.getAttribute("aria-expanded")).toBe("true");
        expect(document.activeElement).toBe(screen.getByTestId("time-lamp-slot-1"));
        expect(screen.getByTestId("time-lamp-panel-running").textContent).toContain("No active timer.");
    });

    it("running: the success colour, a dot, and 'running' in its name with the account's time today", async () => {
        await mount(running(trackState(), 2, 600));
        const b = button();
        expect(b.getAttribute("aria-label")).toBe("Time tracker, running: Acme Corp · advisory, 1h 10m");
        expect(b.getAttribute("title")).toBe("Time tracker, running: Acme Corp · advisory, 1h 10m");
        expect(b.className).toContain("btn-success");
        expect(b.className).not.toContain("btn-primary");
        expect(screen.getByTestId("timer-button-dot")).toBeTruthy();
        await fireEvent.click(b);
        expect(document.activeElement).toBe(screen.getByTestId("time-lamp-slot-2"));
    });

    it("Escape, T, the close button or a click outside closes it, focus back on the button; T doesn't open it", async () => {
        await mount();
        await press("T");
        expect(panels()).toHaveLength(0);

        await fireEvent.click(button());
        await press("Escape", document.activeElement as HTMLElement);
        await settle();
        expect(panels()).toHaveLength(0);
        expect(document.activeElement).toBe(button());

        await fireEvent.click(button());
        await press("T", document.activeElement as HTMLElement);
        await settle();
        expect(panels()).toHaveLength(0);
        expect(document.activeElement).toBe(button());

        await fireEvent.click(button());
        await fireEvent.click(screen.getByTestId("time-lamp-close"));
        await settle();
        expect(panels()).toHaveLength(0);
        expect(document.activeElement).toBe(button());

        await fireEvent.click(button());
        await fireEvent.pointerDown(document.body);
        await settle();
        expect(panels()).toHaveLength(0);

        // A click on the button itself closes it rather than reopening it.
        await fireEvent.click(button());
        await clickLikeAPointer(button());
        await settle();
        expect(panels()).toHaveLength(0);
    });

    it("its panel's keys work while it is open", async () => {
        const {api} = await mount();
        await fireEvent.click(button());
        await press("3", document.activeElement as HTMLElement);
        await vi.waitFor(() => expect(api.toggle).toHaveBeenCalledWith({slot: 3}));
    });

    it("before setup, its panel points to Track's setup", async () => {
        await mount(trackState({configured: false}));
        expect(button().getAttribute("aria-label")).toBe("Time tracker");
        await fireEvent.click(button());
        const link = screen.getByTestId("time-lamp-panel-setup");
        expect(link.textContent?.trim()).toBe("Set up time tracking");
        expect(link.getAttribute("href")).toBe("/app/time/track");
        expect(document.activeElement).toBe(link);
    });

    it("opens on the account search when asked (New → Start timer…); Escape there leaves the panel on slot 0", async () => {
        const {panel} = await mount();
        panel.open("button", {search: true});
        const picker = await screen.findByTestId("time-picker");
        expect(panel.search).toBe(false);
        expect(within(picker).getByRole("heading").textContent).toBe("Track another account");
        await settle();
        expect(document.activeElement).toBe(within(picker).getByTestId("time-picker-input"));
        await press("Escape", within(picker).getByTestId("time-picker-input"));
        await settle();
        expect(screen.queryByTestId("time-picker")).toBeNull();
        expect(panels()).toHaveLength(1);
        expect(document.activeElement).toBe(screen.getByTestId("time-lamp-slot-0"));

        // Asked again while it is open, the search comes up again.
        panel.open("button", {search: true});
        expect(await screen.findByTestId("time-picker")).toBeTruthy();
    });

    describe("beside the lamp, on one panel", () => {
        it("a click on the button closes the lamp's panel and opens its own, and the other way round", async () => {
            await mount(trackState(), {lamp: true});
            await clickLikeAPointer(lampButton());
            expect(panels().map((p) => p.dataset.placement)).toEqual(["lamp"]);

            await clickLikeAPointer(button());
            await settle();
            expect(panels().map((p) => p.dataset.placement)).toEqual(["button"]);
            expect(lampButton().getAttribute("aria-expanded")).toBe("false");
            expect(button().getAttribute("aria-expanded")).toBe("true");
            expect(document.activeElement).toBe(screen.getByTestId("time-lamp-slot-1"));

            await clickLikeAPointer(lampButton());
            await settle();
            expect(panels().map((p) => p.dataset.placement)).toEqual(["lamp"]);
            expect(button().getAttribute("aria-expanded")).toBe("false");
        });

        it("opening it at one place closes it at the other, with no click between", async () => {
            const {panel} = await mount(trackState(), {lamp: true});
            await fireEvent.click(button());
            panel.open("lamp", {search: true});
            await screen.findByTestId("time-picker");
            expect(panels().map((p) => p.dataset.placement)).toEqual(["lamp"]);
            expect(button().getAttribute("aria-expanded")).toBe("false");
        });

        it("T closes the button's panel and doesn't open the lamp's; with nothing open, it opens the lamp's", async () => {
            await mount(trackState(), {lamp: true});
            await fireEvent.click(button());
            await press("T", document.activeElement as HTMLElement);
            await settle();
            expect(panels()).toHaveLength(0);
            expect(document.activeElement).toBe(button());

            await press("T");
            expect(panels().map((p) => p.dataset.placement)).toEqual(["lamp"]);
        });
    });
});
