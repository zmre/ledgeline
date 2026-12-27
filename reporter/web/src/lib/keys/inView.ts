// A pick list whose choice moves with the arrow keys while the focus stays
// in its field: the browser scrolls to a focused row, not to a chosen one.

/** On a row, with whether it is the chosen one: scrolls it into view when it becomes so. */
export function inView(row: HTMLElement, chosen: boolean): {update: (chosen: boolean) => void} {
    let was = false;
    const update = (now: boolean): void => {
        if (now && !was) row.scrollIntoView({block: "nearest"});
        was = now;
    };
    update(chosen);
    return {update};
}
