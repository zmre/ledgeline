// The reports' filter in a page's query string: `q=`, beside whatever the page
// keeps there. Pure TS: the store and the layout both use it.

/** The filter in `search`; "" when there is none. */
export const filterInSearch = (search: string): string => new URLSearchParams(search).get("q")?.trim() ?? "";

/** `search` (no leading `?`) with `filter` in it. */
export function searchWithFilter(search: string, filter: string): string {
    if (filter === "") return search;
    const q = new URLSearchParams({q: filter}).toString();
    return search === "" ? q : `${search}&${q}`;
}
