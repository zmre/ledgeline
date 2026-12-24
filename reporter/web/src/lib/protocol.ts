// The messages between the SPA and the widget inside a report frame.
// Both sides are same-origin; every message carries `lr: 1` and
// is checked here before it is acted on. The widget build imports this file.

export type ScrollAction = "line-down" | "line-up" | "half-down" | "half-up" | "page-down" | "page-up" | "top" | "bottom";
export type BlockMove = "next" | "prev" | "first" | "last";
export type SlidesAction = "toggle" | "play" | "pause";

export interface KeyMessage {
    lr: 1;
    type: "key";
    key: string;
    code: string;
    ctrl: boolean;
    meta: boolean;
    alt: boolean;
    shift: boolean;
}

export interface MarkRef {
    series: string;
    x: string;
    value: string;
}

/** Frame → SPA. */
export type FrameMessage =
    | {lr: 1; type: "ready"; path: string; blocks: {id: string; ordinal: number}[]}
    | KeyMessage
    | {lr: 1; type: "expand"; id: string; mark?: MarkRef}
    | {lr: 1; type: "edit"; id: string}
    // The block's hover arrows (alt+↑/↓ with the mouse).
    | {lr: 1; type: "move"; id: string; direction: "up" | "down"}
    | {lr: 1; type: "focus"; id: string | null}
    | {lr: 1; type: "settled"; errors: number}
    // A tap on an empty part of the page: nothing in the report used it.
    | {lr: 1; type: "tap"};

/** SPA → frame. */
export type HostMessage =
    | {lr: 1; type: "changed"; paths: string[]}
    | {lr: 1; type: "scroll"; action: ScrollAction}
    | {lr: 1; type: "block"; move: BlockMove}
    | {lr: 1; type: "theme"; theme: string}
    | {lr: 1; type: "claim"; keys: string[]}
    // MERGE SEAM (editor): focus a block by id (after an edit reloads the page);
    // `keys`: the write was made from the keyboard, so the ring shows.
    | {lr: 1; type: "focus-block"; id: string; keys?: boolean}
    // Play or pause the slides (the `slides-play` action, `a`).
    | {lr: 1; type: "slides"; action: SlidesAction}
    // What the page keeps clear of the screen's edges, CSS px (the iOS app).
    | {lr: 1; type: "insets"; top: number; right: number; bottom: number; left: number};

export const SCROLL_ACTIONS: readonly ScrollAction[] = ["line-down", "line-up", "half-down", "half-up", "page-down", "page-up", "top", "bottom"];
export const BLOCK_MOVES: readonly BlockMove[] = ["next", "prev", "first", "last"];
export const SLIDES_ACTIONS: readonly SlidesAction[] = ["toggle", "play", "pause"];

const isObject = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null;
const isString = (value: unknown): value is string => typeof value === "string";
const isBool = (value: unknown): value is boolean => typeof value === "boolean";
/** A plausible inset: the largest (a notch, a home indicator) are well under 200px. */
const isInset = (value: unknown): value is number => typeof value === "number" && value >= 0 && value <= 200;
const isStrings = (value: unknown): value is string[] => Array.isArray(value) && value.every(isString);
const short = (value: unknown, max = 200): value is string => isString(value) && value.length <= max;

/** The longest series, x or value a mark may carry (labels can be long). */
const MARK_MAX = 1000;

const isMarkRef = (mark: unknown): mark is MarkRef => isObject(mark) && short(mark.series, MARK_MAX) && short(mark.x, MARK_MAX) && short(mark.value, MARK_MAX);

/** A message the widget may send, or null. */
export function frameMessage(data: unknown): FrameMessage | null {
    if (!isObject(data) || data.lr !== 1) return null;
    switch (data.type) {
        case "ready":
            return short(data.path, 4096) && Array.isArray(data.blocks) && data.blocks.every((b) => isObject(b) && short(b.id) && typeof b.ordinal === "number")
                ? (data as FrameMessage)
                : null;
        case "key":
            return short(data.key, 40) && short(data.code, 40) && isBool(data.ctrl) && isBool(data.meta) && isBool(data.alt) && isBool(data.shift)
                ? (data as FrameMessage)
                : null;
        case "expand": {
            if (!short(data.id)) return null;
            if (data.mark === undefined || isMarkRef(data.mark)) return data as FrameMessage;
            // A mark it can't use (a long label, say) still opens the block,
            // just without a mark picked.
            return {lr: 1, type: "expand", id: data.id};
        }
        case "edit":
            return short(data.id) ? (data as FrameMessage) : null;
        case "move":
            return short(data.id) && (data.direction === "up" || data.direction === "down") ? (data as FrameMessage) : null;
        case "focus":
            return data.id === null || short(data.id) ? (data as FrameMessage) : null;
        case "settled":
            return typeof data.errors === "number" ? (data as FrameMessage) : null;
        case "tap":
            return {lr: 1, type: "tap"};
        default:
            return null;
    }
}

/** A message the SPA may send, or null. */
export function hostMessage(data: unknown): HostMessage | null {
    if (!isObject(data) || data.lr !== 1) return null;
    switch (data.type) {
        case "changed":
            return isStrings(data.paths) ? (data as HostMessage) : null;
        case "scroll":
            return (SCROLL_ACTIONS as readonly unknown[]).includes(data.action) ? (data as HostMessage) : null;
        case "block":
            return (BLOCK_MOVES as readonly unknown[]).includes(data.move) ? (data as HostMessage) : null;
        case "theme":
            return short(data.theme, 40) ? (data as HostMessage) : null;
        case "claim":
            return isStrings(data.keys) && data.keys.length <= 500 ? (data as HostMessage) : null;
        case "focus-block":
            return short(data.id) && (data.keys === undefined || isBool(data.keys)) ? (data as HostMessage) : null;
        case "slides":
            return (SLIDES_ACTIONS as readonly unknown[]).includes(data.action) ? (data as HostMessage) : null;
        case "insets":
            return isInset(data.top) && isInset(data.right) && isInset(data.bottom) && isInset(data.left) ? (data as HostMessage) : null;
        default:
            return null;
    }
}

/** The key a keydown carries, as a message. */
export function keyMessage(event: {key: string; code: string; ctrlKey: boolean; metaKey: boolean; altKey: boolean; shiftKey: boolean}): KeyMessage {
    return {lr: 1, type: "key", key: event.key, code: event.code, ctrl: event.ctrlKey, meta: event.metaKey, alt: event.altKey, shift: event.shiftKey};
}
