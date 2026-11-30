// Which swipe card has its actions open (Ledgeline plan 42): one at a time,
// as in Mail. Opening one closes any other, in whichever list it is; a scroll
// of the list does not. A card names itself by its list's key: the journal's
// transaction index, an invoice's path.

export type SwipeId = string | number;

let open = $state<SwipeId | null>(null);

export const swipeOpen = {
    /** The open card's id, or null. */
    get current(): SwipeId | null {
        return open;
    },
    set(id: SwipeId | null): void {
        open = id;
    },
};
