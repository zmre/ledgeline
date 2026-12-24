// Dashboards and slides without controls, in the iOS app: the native bar, the
// status bar and the + button are hidden until a tap on an empty part of the
// page, and hide again a few seconds later. Documents and Metrics keep them.
import {postNative} from "#ui/native/detect.js";
import type {View} from "#lib/types.js";

/** How long the controls stay after a tap. */
export const CONTROLS_MS = 4000;

/** Whether a report shown as `view` fills the screen. */
export const isImmersive = (view: View | null): boolean => view === "dashboard" || view === "slides";

export class Controls {
    /** Shown by a tap, over a page that hides them. */
    shown = $state(false);
    #timer: ReturnType<typeof setTimeout> | undefined;

    /** A tap on an empty part of the report: show them for a while, or hide them now. */
    tap(): void {
        if (this.shown) this.hide();
        else this.show();
    }

    show(): void {
        this.shown = true;
        clearTimeout(this.#timer);
        this.#timer = setTimeout(() => (this.shown = false), CONTROLS_MS);
    }

    hide(): void {
        clearTimeout(this.#timer);
        this.shown = false;
    }
}

export const controls = new Controls();

/** Tell the app whether to hide its bar (`ChromeMessage` in NativeBridge.swift). */
export function publishChrome(hidden: boolean, immersive: boolean): boolean {
    return postNative({type: "chrome", hidden, immersive});
}

const HINT_KEY = "ledgeline-reporter.controls-hint";

/** True the first time only: say how to get the controls back. */
export function controlsHintDue(storage: Pick<Storage, "getItem" | "setItem">): boolean {
    try {
        if (storage.getItem(HINT_KEY) !== null) return false;
        storage.setItem(HINT_KEY, "1");
        return true;
    } catch {
        return false;
    }
}
