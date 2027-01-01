// Where the transaction list sits in a page that scrolls too.
//
// From `md` the list has its own scroller, and with Insights open the page
// around it is taller than the window. Two questions follow, both in viewport
// px: how far the page must move for a row to be on screen, and whether the
// list has reached its place yet. `cover` is what hides the top of the window
// (the header, or the iOS app's native bar).

export interface Band {
    top: number;
    bottom: number;
}

/** Layout is fractional at some interface scales and zooms: a px either way is "there". */
const SLACK = 1;

/**
 * How far to scroll the page so that `row` is on screen: 0 when it already is,
 * else what puts the whole list (from `listTop` down) under the cover, so the
 * next moves stay inside the list and the page moves once rather than row by
 * row. A window too short for the list goes on to the row itself. The browser
 * stops at the page's end, where the list and its footer are both in full view.
 */
export function pageShift(row: Band, listTop: number, cover: number, windowHeight: number): number {
    if (row.top >= cover - SLACK && row.bottom <= windowHeight + SLACK) return 0;
    const toList = listTop - cover;
    const rowTop = row.top - toList;
    const stillBelow = row.bottom - toList - windowHeight;
    return toList + Math.max(0, Math.min(stillBelow, rowTop - cover));
}

/** Whether the list has all the room it will get: the page has `pageLeft` px left to scroll, or the list is at the cover. */
export function listInPlace(listTop: number, cover: number, pageLeft: number): boolean {
    return pageLeft <= SLACK || listTop <= cover + SLACK;
}
