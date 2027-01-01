// The imperative half of a journal drill-down: set the filter, then navigate.
//
// Split from `filters/journalTarget.ts` so the target→search arithmetic stays
// testable in the node project without SvelteKit's router around it.
//
// `filters.replace` AND the query string, belt and braces: the journal route's
// URL restore is a one-shot `onMount`, so navigating to a route that is already
// mounted would not re-read the search. The store write is what actually takes
// effect there; the query string is what makes the destination linkable and
// survive a reload.

import {goto} from "$app/navigation";
import {resolve} from "$app/paths";
import {page} from "$app/state";
import {endOfMonth} from "#lib/accrual/model.js";
import {journalSearch, targetToFilter, type JournalTarget} from "#lib/filters/journalTarget.js";
import {expandKeyOf, recognitionExpand} from "#lib/journal/recognitionExpand.svelte.js";
import {filters} from "#lib/stores/filters.svelte.js";
import {reportFilter, withinReport} from "#lib/stores/reportFilter.svelte.js";

export async function openJournal(target: JournalTarget): Promise<void> {
    filters.replace(targetToFilter(target));
    // eslint-disable-next-line svelte/no-navigation-without-resolve -- resolve("/") IS the route id; the query string is appended
    await goto(`${resolve("/")}?${journalSearch(target)}`);
}

/**
 * The journal from a report's figure: inside the reports' filter, so it lists
 * what the figure counted. Nothing opens for someone who has gone to another
 * page, or changed the filter, before the engine has said what it finds.
 */
export async function openFromReport(target: JournalTarget): Promise<void> {
    const from = page.url.pathname;
    const {applied} = reportFilter;
    await reportFilter.read();
    if (page.url.pathname !== from || reportFilter.applied !== applied) return;
    return openJournal(withinReport(target));
}

/**
 * Top Transactions' recognition line (and the "Posted N entries" toast): the journal on month `month`
 * (`YYYY-MM`) with its recognition group expanded. Like `openJournal`, the
 * store and the URL both: the journal page may already be mounted (the
 * Insights panel lives on it), where only the store write takes effect.
 */
export async function openRecognitionMonth(month: string, within?: string): Promise<void> {
    const target: JournalTarget = {from: `${month}-01`, to: endOfMonth(month), within};
    filters.replace(targetToFilter(target));
    recognitionExpand.seed([month], expandKeyOf(filters.value));
    // eslint-disable-next-line svelte/no-navigation-without-resolve -- resolve("/") IS the route id; the query string is appended
    await goto(`${resolve("/")}?${journalSearch(target)}&expand=${month}`);
}
