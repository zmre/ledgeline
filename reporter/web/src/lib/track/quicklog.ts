// The quick logger's pure helpers: slot keys, the pin
// list, a request's signature (so `Enter` writes only the entry shown), and
// answering an "ask" by putting the chosen account into the line. The line
// itself is read by the server (one parser: reporter-core's quick and money
// modules). A favourite may be a template, by name.

import {canonical, chordToken, IS_MAC, type KeyEventLike} from "#ui/keys/chord.js";
import type {Favourite, QuickPreview, Slot} from "./types.js";

/** How many favourites are pinned (slots 1–5; recents are 6–0). */
export const PINNED = 5;

/** The slot keys in order: `⌘⌥1` … `⌘⌥9`, `⌘⌥0`. */
export const SLOT_DIGITS = [1, 2, 3, 4, 5, 6, 7, 8, 9, 0] as const;

/** The binding for slot `digit` (`mod+alt+3`). */
export const slotKeys = (digit: number): string => `mod+alt+${digit}`;

/** What the slot and pin keys start with, as shown: `⌘⌥`3, `Ctrl+Alt+`P. */
export const slotHint = (mac: boolean = IS_MAC): string => (mac ? "⌘⌥" : "Ctrl+Alt+");

/** The slot a binding names (`"mod+alt+3"` → 3), or null. */
export function slotOfKeys(keys: string | undefined): number | null {
    const match = /^mod\+alt\+([0-9])$/.exec(keys ?? "");
    return match === null ? null : Number(match[1]);
}

/** The slot a keydown picks (`⌘⌥3` on a Mac, `Ctrl+Alt+3` elsewhere), or null. */
export function slotOfEvent(event: KeyEventLike, mac = IS_MAC): number | null {
    const token = chordToken(event);
    for (const digit of SLOT_DIGITS) if (token === canonical(slotKeys(digit), mac)) return digit;
    return null;
}

/** Whether a keydown is the pin key (`⌘⌥P` / `Ctrl+Alt+P`). */
export function isPinEvent(event: KeyEventLike, mac = IS_MAC): boolean {
    return chordToken(event) === canonical("mod+alt+p", mac);
}

/** What a slot shows: `fitness:run`, `assets:cash → expenses:coffee`, or `Lift (template)`; `time:admin (business)` beside its twin. */
export function slotLabel(slot: Pick<Favourite, "account" | "from" | "template"> & {place?: string | null}): string {
    if (slot.template !== null && slot.template !== undefined) return `${slot.template} (template)`;
    const what = slot.from === null || slot.from === undefined ? slot.account : `${slot.from} → ${slot.account}`;
    return slot.place === null || slot.place === undefined ? what : `${what} (${slot.place})`;
}

/** A template's favourite. */
export const templateFavourite = (name: string): Favourite => ({account: "", from: null, commodity: null, template: name});

/** Two favourites name the same thing (account, pair and commodity, or template), in the same journal where both say one. */
export function sameFavourite(a: Favourite, b: Favourite): boolean {
    const [one, other] = [a.journal ?? null, b.journal ?? null];
    return (
        (one === null || other === null || one === other) &&
        (a.template ?? null) === (b.template ?? null) &&
        a.account === b.account &&
        (a.from ?? null) === (b.from ?? null) &&
        (a.commodity ?? null) === (b.commodity ?? null)
    );
}

/** The favourite a preview would pin: the tracker and its unit, or the money pair and its commodity. */
export function favouriteOf(preview: QuickPreview): Favourite {
    return preview.type === "money"
        ? {account: preview.to, from: preview.from, commodity: preview.commodity, journal: preview.journal}
        : {account: preview.tracker, from: null, commodity: preview.unit, journal: preview.journal};
}

/** The pinned favourites from the slots, in order. */
export function pinnedOf(slots: readonly Slot[]): Favourite[] {
    return slots
        .filter((s) => s.kind === "pinned")
        .map((s) =>
            s.template !== null && s.template !== undefined
                ? templateFavourite(s.template)
                : {account: s.account, from: s.from ?? null, commodity: s.commodity ?? null, journal: s.journal ?? null}
        );
}

export type PinChange = {pinned: Favourite[]; said: string} | {error: string};

/** Pin `favourite` (at the end), or unpin it when it is pinned already. */
export function togglePin(pinned: readonly Favourite[], favourite: Favourite, mac: boolean = IS_MAC): PinChange {
    const at = pinned.findIndex((p) => sameFavourite(p, favourite));
    const label = slotLabel(favourite);
    if (at >= 0) return {pinned: pinned.filter((_, i) => i !== at), said: `Unpinned ${label}.`};
    if (pinned.length >= PINNED) return {error: `${PINNED} favourites are pinned already; unpin one first (pick it, then ${slotHint(mac)}P).`};
    return {pinned: [...pinned, favourite], said: `Pinned ${label} as ${slotHint(mac)}${pinned.length + 1}.`};
}

/** What a request asks, as one string: a preview answers the request with the same signature. */
export function signature(line: string, date: string, pick: Favourite | null, journal: string | null = null): string {
    const {account = null, from = null, commodity = null, template = null, journal: own = null} = pick ?? {};
    return JSON.stringify([line.trim(), date.trim(), account, from, commodity, template, own, journal]);
}

/** `line` with the first whole word `word` replaced by `account` (an "ask" answered). */
export function answerAsk(line: string, word: string, account: string): string {
    const [words, ...note] = line.split(";");
    const parts = words.split(/(\s+)/);
    const at = parts.findIndex((p) => p === word);
    if (at < 0) return line;
    parts[at] = account;
    return [parts.join(""), ...note].join(";");
}

/** A day as the date chip shows it: `Today`, `Yesterday`, else `Mon 7 Dec`. */
export function dayLabel(date: string, today: string, yesterday: string): string {
    if (date === today) return "Today";
    if (date === yesterday) return "Yesterday";
    const [y, m, d] = date.split("-").map(Number);
    return new Date(Date.UTC(y, m - 1, d)).toLocaleDateString(undefined, {weekday: "short", day: "numeric", month: "short", timeZone: "UTC"});
}
