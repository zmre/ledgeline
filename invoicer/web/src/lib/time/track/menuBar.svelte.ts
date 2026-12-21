// Ledgeline Timer, the macOS menu bar timer that comes inside the
// Invoicer's app: whether it can be opened here, opening it, and the
// tracker panel's first-use card that offers it ("Keep the timer in the
// menu bar?"). Settings' "Open the menu bar timer" opens it through here too.
//
// - `available` is the engine's answer (`GET /api/timer`): true only in the
//   macOS desktop app with the Timer in its bundle, never in the iOS app
//   (not even asked there), a browser on `--server`, Windows or Linux.
// - The card shows in the open panel while the Timer is available, the
//   question is unanswered (`menuBarTimer` is `ask`, once the saved prefs
//   have loaded) and time tracking is set up, on its first use this
//   session: the first time the panel opens with all of that true, so the
//   next time it opens after setup finishes, or after the app starts. It
//   stays while that panel is open, and goes with it.
// - Open menu bar timer opens it (`POST /api/timer/open`), then answers
//   `on`; Not now hides it for this session; No thanks answers `off`.
import {isNative} from "#ui/native/detect.js";
import {errorText} from "#lib/labels.js";
import {httpTimerApi, type TimerApi} from "#lib/time/api/timer.js";
import {uiPrefs, type MenuBarChoice} from "#lib/uiPrefs.svelte.js";

/** The saved prefs the card reads and answers. */
export interface MenuBarPrefs {
    readonly uiPrefsReady: boolean;
    menuBarTimer: MenuBarChoice;
}

export class MenuBarTimer {
    /** Whether the Timer can be opened here: false until the engine says so. */
    available = $state(false);
    /** An open under way: its buttons wait. */
    busy = $state(false);
    /** Why the last open didn't go through, in words; cleared by the next. */
    error = $state<string | null>(null);

    readonly #api: TimerApi;
    readonly #prefs: MenuBarPrefs;
    readonly #ask: () => boolean;
    /** The card is up in the open panel. */
    #showing = $state(false);
    /** The card had its first use this session (or Not now answered it). */
    #used = false;

    /** `ask`: whether there is an engine worth asking (not the iOS app). */
    constructor(api: TimerApi = httpTimerApi, prefs: MenuBarPrefs = uiPrefs, ask: () => boolean = () => !isNative()) {
        this.#api = api;
        this.#prefs = prefs;
        this.#ask = ask;
    }

    /** Ask the engine whether the Timer can be opened here. A failure means it can't. */
    async refresh(): Promise<void> {
        if (!this.#ask()) return;
        try {
            this.available = (await this.#api.status()).available;
        } catch (error) {
            this.available = false;
            console.warn("menu bar timer:", error);
        }
    }

    /** Whether the question stands, over books where time tracking is `configured` or not. */
    #askable(configured: boolean): boolean {
        return configured && this.available && this.#prefs.uiPrefsReady && this.#prefs.menuBarTimer === "ask";
    }

    /** The tracker's panel opened: the card's first use, if this is it. */
    panelOpened(configured: boolean): void {
        if (this.#used || !this.#askable(configured)) return;
        this.#used = true;
        this.#showing = true;
        this.error = null;
    }

    /** The tracker's panel closed: the card goes with it. */
    panelClosed(): void {
        this.#showing = false;
    }

    /** Whether the card shows in the open panel now. */
    offered(configured: boolean): boolean {
        return this.#showing && this.#askable(configured);
    }

    /** Open menu bar timer (and Settings' button): open it, then the question is answered `on`. False, with `error`, when it didn't open. */
    async open(): Promise<boolean> {
        this.busy = true;
        this.error = null;
        try {
            await this.#api.open();
            this.#prefs.menuBarTimer = "on";
            this.#showing = false;
            return true;
        } catch (error) {
            this.error = `The menu bar timer didn't open. ${errorText(error)}`;
            return false;
        } finally {
            this.busy = false;
        }
    }

    /** Not now: not again this session. */
    later(): void {
        this.#used = true;
        this.#showing = false;
    }

    /** No thanks: never asked again. */
    decline(): void {
        this.#prefs.menuBarTimer = "off";
        this.#showing = false;
    }
}

/** The app's: the layout asks the engine on start, and hands it to the lamp and the timer button. */
export const menuBarTimer = new MenuBarTimer();
