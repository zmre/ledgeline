// A finger for SwipeCard's component tests, here and in the apps: synthetic
// pointer events on the card's moving layer (jsdom has no touch, but
// SwipeCard reads only pointer events).

import {fireEvent} from "@testing-library/svelte";

/** One finger from clientX `from` to `to`, sideways (past the slop first, so the axis is decided), then let go. */
export async function swipe(el: Element, from: number, to: number, pointerType = "touch"): Promise<void> {
    const common = {pointerId: 1, pointerType, clientY: 100, isPrimary: true};
    await fireEvent.pointerDown(el, {...common, clientX: from});
    await fireEvent.pointerMove(el, {...common, clientX: from + Math.sign(to - from) * 20});
    await fireEvent.pointerMove(el, {...common, clientX: to});
    await fireEvent.pointerUp(el, {...common, clientX: to});
}

/** The moving layer of the swipe card around `inside` (the element that takes the pointer events). */
export function swipeLayer(inside: Element): HTMLElement {
    const layer = inside.closest<HTMLElement>('[data-testid="swipe-card"] > [role="presentation"]');
    if (layer === null) throw new Error("not inside a swipe card");
    return layer;
}
