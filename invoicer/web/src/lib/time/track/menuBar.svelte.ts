// Ledgeline Timer, the macOS menu bar timer that comes inside the
// Invoicer's app: whether it can be opened here, opening it, and the
// tracker panel's first-use card that offers it ("Keep the timer in the
// menu bar?"). Every place that opens it opens it through here: the card,
// the panel's foot and `m`, Track's button and `m`, and Settings' "Open the
// menu bar timer". The engine shows the Timer's panel each time.
//
// - `available` is the engine's answer (`GET /api/timer`): true only in the
//   macOS desktop app with the Timer in its bundle, never in the iOS app
//   (not even asked there), a browser on `--server`, Windows or Linux. An
//   open the engine refuses as `timer-unavailable` makes it false too, so
//   no place goes on offering an open that can't work.
// - `menuBarTimer` (the shared prefs) is whether the Invoicer opens the
//   Timer as it starts: `on` does, `off` doesn't, and `ask` doesn't yet,
//   the card's question standing. Settings' "Open it when the Invoicer
//   starts" sets it; the engine reads it at start.
// - The card shows in the open panel while the Timer is available, the
//   question is unanswered (`menuBarTimer` is `ask`, once the saved prefs
//   have been read: a failed read never asks) and time tracking is set up,
//   on its first use this session: the first time the panel opens with all
//   of that true, so the next time it opens after setup finishes, or after
//   the app starts. It stays while that panel is open, and goes with it.
// - An open from any place (`POST /api/timer/open`, as the app menu's
//   Open Menu Bar Timer) answers an unanswered question `on`, and leaves an
//   answer alone: an `off` opened by hand stays `off`. The engine saves
//   that, from the file; this side only shows it at once, and only once the
//   saved prefs have been read. Not now hides the card for this session;
//   No thanks answers `off`.
// - Each place that opens it (the card, the panel, Track, Settings) has its
//   own error, so a failure in one never shows in another.
// - `hotkey` names the Timer's activation key as saved (`timer.hotkey`), for
//   the words the card and Settings show.
import {isNative} from "#ui/native/detect.js";
import {EditorApiError} from "#lib/editorApi.js";
import {errorText} from "#lib/labels.js";
import {httpTimerApi, type TimerApi} from "#lib/time/api/timer.js";
import {uiPrefs, type MenuBarChoice} from "#lib/uiPrefs.svelte.js";
import {hotkeyText} from "./hotkey.js";

/** The saved prefs the card reads and answers. */
export interface MenuBarPrefs {
    /** Whether the saved prefs have been read (not merely tried). */
    readonly uiPrefsLoaded: boolean;
    menuBarTimer: MenuBarChoice;
    /** The Timer's activation key as saved, or null for its default. */
    readonly timerHotkey: string | null;
}

/** Where an open was asked for: the tracker panel's card, the panel itself (its foot, `m`), Track, or Settings. */
export type OpenedFrom = "card" | "panel" | "track" | "settings";

export class MenuBarTimer {
    /** Whether the Timer can be opened here: false until the engine says so. */
    available = $state(false);
    /** An open under way: its buttons wait, in every place. */
    busy = $state(false);

    readonly #api: TimerApi;
    readonly #prefs: MenuBarPrefs;
    readonly #ask: () => boolean;
    /** Why the last open from each place didn't go through, in words; cleared by the next. */
    #errors = $state<Record<OpenedFrom, string | null>>({card: null, panel: null, track: null, settings: null});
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

    /** The Timer's activation key as the Mac shows it: `⌃⌥⌘T` unless another was saved. */
    get hotkey(): string {
        return hotkeyText(this.#prefs.timerHotkey);
    }

    /** Why the last open from `from` didn't go through, or null. */
    errorAt(from: OpenedFrom): string | null {
        return this.#errors[from];
    }

    /** Forget `from`'s last failure (Track or Settings showing again; the card's and the panel's go as the panel opens). */
    clearError(from: OpenedFrom): void {
        this.#errors[from] = null;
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

    /** Whether the question stands, over books where time tracking is `configured` or not, the Timer aside. */
    #unanswered(configured: boolean): boolean {
        return configured && this.#prefs.uiPrefsLoaded && this.#prefs.menuBarTimer === "ask";
    }

    /** The tracker's panel opened: its last failure is old news, and the card has its first use, if this is it. */
    panelOpened(configured: boolean): void {
        this.#errors.panel = null;
        if (this.#used || !this.available || !this.#unanswered(configured)) return;
        this.#used = true;
        this.#showing = true;
        this.#errors.card = null;
    }

    /** The tracker's panel closed: the card goes with it. */
    panelClosed(): void {
        this.#showing = false;
    }

    /** Whether the card shows in the open panel now: while the Timer can open, or to say why it couldn't. */
    offered(configured: boolean): boolean {
        return this.#showing && this.#unanswered(configured) && (this.available || this.#errors.card !== null);
    }

    /** Open the menu bar timer, from `from`: an unanswered question is then answered `on`, an answer kept. False, with `errorAt(from)`, when it didn't open. */
    async open(from: OpenedFrom): Promise<boolean> {
        this.busy = true;
        this.#errors[from] = null;
        try {
            await this.#api.open();
            // As the engine saved it; never over an answer that merely wasn't read.
            if (this.#prefs.uiPrefsLoaded && this.#prefs.menuBarTimer === "ask") this.#prefs.menuBarTimer = "on";
            this.#showing = false;
            return true;
        } catch (error) {
            if (error instanceof EditorApiError && error.code === "timer-unavailable") this.available = false;
            this.#errors[from] = `The menu bar timer didn't open. ${errorText(error)}`;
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
