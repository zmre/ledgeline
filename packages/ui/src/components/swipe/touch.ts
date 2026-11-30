// When a list offers swipe cards (plan 51 phase 4): on a touch-only device
// (no fine pointer anywhere: the rule `keyHintsShown` uses, Ledgeline plan
// 42), and below `md`, where a table would have to scroll sideways and so
// could not also be swiped. A desktop with a mouse keeps its table at any
// width; an iPad keeps it at its width. SwipeCard itself also ignores mouse
// pointers, so a touch laptop's mouse never drags a card.

import {keyHintsShown} from "#ui/keys/hint.svelte.js";
import {belowMd} from "#ui/ui/appWidth.svelte.js";

/** No fine pointer (mouse, trackpad) is attached. Reactive. */
export function touchOnly(): boolean {
    return !keyHintsShown();
}

/** Whether a list shows swipeable cards instead of its table. Reactive. */
export function swipeCards(): boolean {
    return touchOnly() && belowMd();
}
